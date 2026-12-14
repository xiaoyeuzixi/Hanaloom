use crate::{http, vault};
use hanaloom_core::{
    AppError, Command, Mutation, SearchConnection, SearchProvider, Snapshot, Store, WebSource,
    search_query,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use zeroize::Zeroizing;

mod page;
pub use page::fetch_page;

pub fn now() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(u32::MAX.into()) as u32
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchSettings {
    pub provider: SearchProvider,
    pub base_url: String,
    pub key: Option<String>,
    #[serde(default)]
    pub clear_key: bool,
}

fn endpoint(kind: SearchProvider, base: &str) -> Result<String, AppError> {
    match kind {
        SearchProvider::Mwmbl => Ok("https://api.mwmbl.org/api/v2/search/".into()),
        SearchProvider::Deepseek => {
            let base = http::normalize_url(if base.trim().is_empty() {
                "https://api.deepseek.com"
            } else {
                base
            })?;
            if base.ends_with("/tools/search") {
                Ok(base)
            } else if base.ends_with("/v1") {
                Ok(format!("{base}/tools/search"))
            } else {
                Ok(format!("{base}/v1/tools/search"))
            }
        }
        SearchProvider::Searxng => {
            let base = http::normalize_url(base)?;
            Ok(if base.ends_with("/search") {
                base
            } else {
                format!("{base}/search")
            })
        }
    }
}

pub fn save(
    store: &mut Store,
    revision: u32,
    settings: Option<SearchSettings>,
) -> Result<Snapshot, AppError> {
    let old = store.snapshot()?.search;
    let mut created = None;
    let connection = if let Some(settings) = settings {
        let endpoint = endpoint(settings.provider, &settings.base_url)?;
        let matching = old
            .as_ref()
            .filter(|c| c.provider == settings.provider && c.endpoint == endpoint);
        let key = Zeroizing::new(settings.key.unwrap_or_default());
        if key.len() > 16384 || key.chars().any(char::is_control) {
            return Err(AppError::new("invalid_key", "搜索密钥含非法字符或过长。"));
        }
        let credential_id = if settings.provider == SearchProvider::Mwmbl || settings.clear_key {
            None
        } else if !key.is_empty() {
            Some(Uuid::new_v4().to_string())
        } else {
            matching.and_then(|c| c.credential_id.clone())
        };
        if settings.provider == SearchProvider::Deepseek && credential_id.is_none() {
            return Err(AppError::new(
                "search_key",
                "请填写当前 DeepSeek 搜索地址对应的密钥。",
            ));
        }
        if let Some(id) = &credential_id
            && !key.is_empty()
        {
            vault::put(id, &key)?;
            created = Some(id.clone());
        }
        Some(
            if let Some(prev) = matching.filter(|c| c.credential_id == credential_id) {
                prev.clone()
            } else {
                SearchConnection {
                    id: Uuid::new_v4().to_string(),
                    provider: settings.provider,
                    endpoint,
                    credential_id,
                    verified_at: None,
                }
            },
        )
    } else {
        None
    };
    let keep = connection.as_ref().and_then(|c| c.credential_id.clone());
    let state = store.apply(Mutation {
        expected_revision: revision,
        command: Command::SetSearchConnection { connection },
    });
    match state {
        Ok(state) => {
            if let Some(id) = old.and_then(|c| c.credential_id)
                && Some(&id) != keep.as_ref()
            {
                vault::remove(&id)?;
            }
            Ok(state)
        }
        Err(e) => {
            if let Some(id) = created {
                vault::remove(&id)?;
            }
            Err(e)
        }
    }
}

pub fn mark_verified(store: &mut Store, id: &str) -> Result<Snapshot, AppError> {
    let state = store.snapshot()?;
    let mut connection = state
        .search
        .filter(|c| c.id == id)
        .ok_or_else(|| AppError::new("conflict", "搜索连接已更改，请验证当前连接。"))?;
    connection.verified_at = Some(now());
    store.apply(Mutation {
        expected_revision: state.revision,
        command: Command::SetSearchConnection {
            connection: Some(connection),
        },
    })
}

pub async fn search(
    connection: &SearchConnection,
    query: &str,
    origin: &str,
) -> Result<SearchResults, AppError> {
    let query = search_query(query)?;
    let client = http::client()?;
    let mut request = match connection.provider {
        SearchProvider::Deepseek => client
            .post(&connection.endpoint)
            .json(&serde_json::json!({"query":query,"count":5})),
        SearchProvider::Searxng | SearchProvider::Mwmbl => {
            let mut url = Url::parse(&connection.endpoint)
                .map_err(|_| AppError::new("invalid_url", "搜索服务地址无效。"))?;
            url.query_pairs_mut().append_pair("q", query);
            if connection.provider == SearchProvider::Searxng {
                url.query_pairs_mut().append_pair("format", "json");
            }
            client.get(url)
        }
    };
    if let Some(id) = &connection.credential_id {
        let key = vault::get(id)?;
        request = request.bearer_auth(key.as_str());
    }
    let response = request.send().await.map_err(|e| {
        if e.is_timeout() {
            AppError::new("search_timeout", "联网搜索超时，请稍后重试。")
        } else {
            AppError::new("search_network", "无法连接搜索服务，请检查地址和网络。")
        }
    })?;
    let status = response.status();
    if !status.is_success() {
        let reason = match status.as_u16() {
            401 | 403 => "搜索服务拒绝访问，请核对密钥、权限及 JSON 输出设置。",
            402 => "搜索额度不足。",
            429 => "搜索服务限流，请稍后重试。",
            300..=399 => "搜索服务返回重定向，请填写最终服务地址。",
            _ => "搜索服务未能完成请求。",
        };
        return Err(AppError::new(
            &format!("search_http_{}", status.as_u16()),
            reason,
        ));
    }
    parse_results(
        connection.provider,
        &http::read_json(response).await?,
        origin,
    )
}

pub struct SearchResults {
    pub sources: Vec<WebSource>,
    pub partial: bool,
}

fn parse_results(
    provider: SearchProvider,
    value: &serde_json::Value,
    origin: &str,
) -> Result<SearchResults, AppError> {
    let rows = value
        .get("results")
        .and_then(|x| x.as_array())
        .ok_or_else(|| {
            AppError::new(
                "search_protocol",
                "搜索服务未返回有效结果列表，请检查接口与 JSON 输出。",
            )
        })?;
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    for row in rows {
        let Some(url) = row["url"].as_str().and_then(|s| Url::parse(s).ok()) else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.as_str().len() > 2048
        {
            continue;
        }
        let Some(title) = row["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut canonical = url.clone();
        canonical.set_fragment(None);
        if !seen.insert(canonical) {
            continue;
        }
        let snippet = match provider {
            SearchProvider::Deepseek => &row["snippet"],
            _ => &row["content"],
        };
        results.push(WebSource {
            id: format!(
                "W{}-{}",
                origin.replace('-', "").chars().take(12).collect::<String>(),
                results.len() + 1
            ),
            title: title.chars().take(220).collect(),
            url: url.into(),
            snippet: snippet
                .as_str()
                .unwrap_or("")
                .trim()
                .chars()
                .take(420)
                .collect(),
        });
        if results.len() == 5 {
            break;
        }
    }
    if !rows.is_empty() && results.is_empty() {
        return Err(AppError::new(
            "search_protocol",
            "返回记录缺少可引用的标题或网页地址。",
        ));
    }
    let partial = provider == SearchProvider::Searxng
        && value["unresponsive_engines"]
            .as_array()
            .is_some_and(|engines| !engines.is_empty());
    if rows.is_empty() && partial {
        return Err(AppError::new(
            "search_upstream",
            "上游搜索引擎未响应，本次结果不完整。",
        ));
    }
    Ok(SearchResults {
        sources: results,
        partial,
    })
}
