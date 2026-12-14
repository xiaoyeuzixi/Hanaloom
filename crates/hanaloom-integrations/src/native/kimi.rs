use super::{Scan, add, read, string};
use hanaloom_core::{ApiProtocol, AuthKind};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) fn scan(root: &Path, env: &dyn Fn(&str) -> Option<String>, scan: &mut Scan) {
    let custom = env("KIMI_CODE_HOME").filter(|p| !p.trim().is_empty());
    let path = custom
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".kimi-code"))
        .join("config.toml");
    // 明确指定配置目录，或新版配置已存在时，均以这个文件为准。
    let modern = custom.is_some() || path.exists();
    let path = if modern {
        path
    } else {
        root.join(".kimi/config.toml")
    };
    let Some(config) = read(&path) else { return };
    let Some(providers) = config["providers"].as_object() else {
        return;
    };
    let default = config["default_model"].as_str();
    for (id, p) in providers {
        let (protocol, prefix, default_url) = match p["type"].as_str() {
            Some("openai" | "openai_legacy") => (
                ApiProtocol::OpenAiChat,
                "OPENAI",
                "https://api.openai.com/v1",
            ),
            Some("openai_responses") => (
                ApiProtocol::OpenAiResponses,
                "OPENAI",
                "https://api.openai.com/v1",
            ),
            Some("kimi") => (
                ApiProtocol::OpenAiChat,
                "KIMI",
                "https://api.moonshot.ai/v1",
            ),
            Some("anthropic") => (
                ApiProtocol::Anthropic,
                "ANTHROPIC",
                "https://api.anthropic.com",
            ),
            _ => continue,
        };
        let settings = |suffix: &str| string(p, &format!("/env/{prefix}_{suffix}"));
        let base = string(p, "/base_url")
            .or_else(|| settings("BASE_URL"))
            .unwrap_or_else(|| default_url.into());
        let models = config["models"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, m)| m["provider"].as_str() == Some(id))
            .filter(|(_, m)| m.get("protocol").is_none() && m.get("base_url").is_none())
            .filter_map(|(alias, m)| Some((alias, string(m, "/model")?, m)))
            .collect::<Vec<_>>();
        let key = if let Some(var) = string(p, "/api_key_env") {
            env(&var)
        } else {
            string(p, "/api_key").or_else(|| settings("API_KEY"))
        };
        let blocked = p.get("oauth").is_some()
            || (p.get("api_key_env").is_some() && p.get("api_key").is_some());
        // 保留旧版引用，避免更新目录后同名 provider 被当成旧凭据来源。
        let profile_id = if modern {
            format!("kimiCode:config:{id}")
        } else {
            format!("kimiCode:{id}")
        };
        add(
            scan,
            "kimiCode",
            profile_id,
            format!(
                "Kimi Code · {}",
                string(p, "/display_name").as_deref().unwrap_or(id)
            ),
            base,
            protocol,
            key,
            models.iter().map(|(_, m, _)| m.clone()).collect(),
            AuthKind::ApiKey,
            blocked,
        );
        let candidate = scan.profiles.last_mut().expect("刚添加的 Kimi 配置");
        for (alias, model_id, model) in models {
            let Some(entry) = candidate
                .public
                .models
                .iter_mut()
                .find(|m| m.id == model_id)
            else {
                continue;
            };
            let field = |key: &str| model["overrides"].get(key).or_else(|| model.get(key));
            let size = |key: &str| {
                field(key)
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n > 0)
            };
            entry.name = field("display_name")
                .and_then(Value::as_str)
                .unwrap_or(&model_id)
                .into();
            entry.capabilities.context_window = size("max_context_size");
            entry.capabilities.max_output_tokens = size("max_output_size");
            // 能力列表是附加声明，缺少 image_in 不足以判断不支持图片。
            entry.capabilities.image_input = field("capabilities")
                .and_then(Value::as_array)
                .filter(|v| v.iter().any(|tag| tag == "image_in"))
                .map(|_| true);
            if Some(alias.as_str()) == default {
                candidate.public.model = Some(model_id.clone());
                candidate.current_model = Some(model_id);
            }
        }
    }
}
