use hanaloom_core::{ApiProtocol, AppError, AuthKind, NativeProfile};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;
mod formats;
mod kimi;
mod zcode;

pub struct NativeCandidate {
    pub public: NativeProfile,
    pub base_url: String,
    pub secret: Zeroizing<String>,
    pub auth_kind: AuthKind,
    pub models: Vec<String>,
    pub current_model: Option<String>,
    pub model_metadata: BTreeMap<String, Value>,
}

pub struct Scan {
    pub profiles: Vec<NativeCandidate>,
    pub warnings: Vec<String>,
}

pub fn user_home() -> Result<PathBuf, AppError> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or_else(|| AppError::new("home", "无法找到用户配置目录。"))
}

pub fn scan() -> Scan {
    match user_home() {
        Ok(root) => scan_at(&root, &|key| std::env::var(key).ok()),
        Err(_) => Scan {
            profiles: vec![],
            warnings: vec!["无法读取用户配置目录。".into()],
        },
    }
}

fn read(path: &Path) -> Option<Value> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > 1024 * 1024 {
        return None;
    }
    let text = Zeroizing::new(std::fs::read_to_string(path).ok()?);
    if path.extension().is_some_and(|s| s == "toml") {
        toml::from_str::<toml::Value>(&text)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
    } else if path.extension().is_some_and(|s| s == "yml" || s == "yaml") {
        serde_saphyr::from_str(&text).ok()
    } else {
        json5::from_str(&text).ok()
    }
}

fn string(value: &Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .map(ToOwned::to_owned)
}

fn expand(value: Option<String>, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    value.and_then(|v| {
        if let Some(name) = v.strip_prefix("{env:").and_then(|v| v.strip_suffix('}')) {
            env(name)
        } else if let Some(name) = v.strip_prefix("${").and_then(|v| v.strip_suffix('}')) {
            env(name)
        } else {
            Some(v)
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn add(
    scan: &mut Scan,
    runtime: &str,
    id: String,
    name: String,
    base: String,
    protocol: ApiProtocol,
    secret: Option<String>,
    models: Vec<String>,
    auth_kind: AuthKind,
    blocked: bool,
) {
    let importable = secret.as_ref().is_some_and(|s| !s.is_empty())
        && !blocked
        && super::http::normalize_url(&base).is_ok();
    let note = if blocked {
        "使用原生登录或认证辅助命令，扫描不会执行该命令。"
    } else if importable {
        "可引用已有地址、凭据和模型，原配置保持不变。"
    } else {
        "未找到可直接复用的 API 凭据；原生账号仍由工具管理。"
    };
    let mut models = models;
    let mut seen = std::collections::HashSet::new();
    models.retain(|id| !id.is_empty() && id.len() <= 512 && seen.insert(id.clone()));
    models.truncate(5000);
    scan.profiles.push(NativeCandidate {
        model_metadata: BTreeMap::new(),
        current_model: None,
        public: NativeProfile {
            preset_matches: BTreeMap::new(),
            id,
            runtime_id: runtime.into(),
            name,
            model: models.first().cloned(),
            models: models
                .iter()
                .map(|id| hanaloom_core::ModelEntry {
                    id: id.clone(),
                    name: id.clone(),
                    source: "native".into(),
                    capabilities: Default::default(),
                })
                .collect(),
            protocol,
            importable,
            note: note.into(),
        },
        base_url: base,
        secret: Zeroizing::new(secret.unwrap_or_default()),
        models,
        auth_kind,
    });
}

pub fn scan_at(root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Scan {
    let mut scan = Scan {
        profiles: vec![],
        warnings: vec![],
    };
    let codex = env("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".codex"));
    if let Some(config) = read(&codex.join("config.toml")) {
        let auth = read(&codex.join("auth.json")).unwrap_or(Value::Null);
        let active = string(&config, "/model_provider").unwrap_or_else(|| "openai".into());
        let model = string(&config, "/model").into_iter().collect::<Vec<_>>();
        if let Some(providers) = config.get("model_providers").and_then(Value::as_object) {
            for (id, provider) in providers {
                let mut configured_models = if id == &active { model.clone() } else { vec![] };
                if let Some(profiles) = config.get("profiles").and_then(Value::as_object) {
                    for profile in profiles.values() {
                        let owner =
                            string(profile, "/model_provider").unwrap_or_else(|| active.clone());
                        if &owner == id
                            && let Some(model) = string(profile, "/model")
                        {
                            configured_models.push(model);
                        }
                    }
                }
                let secret = string(provider, "/env_key")
                    .and_then(|k| env(&k))
                    .or_else(|| string(provider, "/experimental_bearer_token"))
                    .or_else(|| {
                        if provider
                            .get("requires_openai_auth")
                            .and_then(Value::as_bool)
                            == Some(true)
                        {
                            string(&auth, "/OPENAI_API_KEY")
                        } else {
                            None
                        }
                    });
                let protocol = if string(provider, "/wire_api").as_deref() == Some("chat") {
                    ApiProtocol::OpenAiChat
                } else {
                    ApiProtocol::OpenAiResponses
                };
                add(
                    &mut scan,
                    "codex",
                    format!("codex:{id}"),
                    format!(
                        "Codex · {}{}",
                        string(provider, "/name").unwrap_or_else(|| id.clone()),
                        if id == &active { "（当前）" } else { "" }
                    ),
                    string(provider, "/base_url").unwrap_or_default(),
                    protocol,
                    secret,
                    configured_models,
                    AuthKind::Bearer,
                    provider.get("auth").is_some() || provider.get("gateway_oauth").is_some(),
                );
                if id == &active
                    && let Some(candidate) = scan.profiles.last_mut()
                {
                    candidate.current_model = model.first().cloned();
                }
            }
        }
        if active == "openai" {
            add(
                &mut scan,
                "codex",
                "codex:openai".into(),
                "Codex · 当前配置".into(),
                env("OPENAI_BASE_URL").unwrap_or_else(|| "https://api.openai.com/v1".into()),
                ApiProtocol::OpenAiResponses,
                env("OPENAI_API_KEY").or_else(|| string(&auth, "/OPENAI_API_KEY")),
                model.clone(),
                AuthKind::Bearer,
                false,
            );
            if let Some(candidate) = scan.profiles.last_mut() {
                candidate.current_model = model.first().cloned();
            }
        }
    }
    for (runtime, folder, name) in [
        ("claudeCode", ".claude", "Claude Code"),
        ("codeBuddy", ".codebuddy", "CodeBuddy"),
        ("codeBuddy", ".codebuddycn", "CodeBuddy 国内版"),
    ] {
        if let Some(config) = read(&root.join(folder).join("settings.json")) {
            let get = |key: &str| {
                (if runtime == "claudeCode" {
                    env(key)
                } else {
                    None
                })
                .or_else(|| string(&config, &format!("/env/{key}")))
            };
            let mut models = [
                "ANTHROPIC_MODEL",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            ]
            .into_iter()
            .filter_map(get)
            .collect::<Vec<_>>();
            if let Some(model) = string(&config, "/model") {
                models.push(model);
            }
            models.dedup();
            let token = get("ANTHROPIC_AUTH_TOKEN");
            let kind = if token.is_some() {
                AuthKind::Bearer
            } else {
                AuthKind::ApiKey
            };
            add(
                &mut scan,
                runtime,
                format!(
                    "{runtime}:{}",
                    if folder == ".codebuddycn" {
                        "cn"
                    } else {
                        "default"
                    }
                ),
                format!("{name} · 当前配置"),
                get("ANTHROPIC_BASE_URL").unwrap_or_else(|| "https://api.anthropic.com".into()),
                ApiProtocol::Anthropic,
                token.or_else(|| get("ANTHROPIC_API_KEY")),
                models,
                kind,
                config.get("apiKeyHelper").is_some(),
            );
        }
    }
    let open_dir = env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".config"))
        .join("opencode");
    // JSONC 优先；空文件或格式失败不抹掉有效 JSON 配置。
    if let Some(config) =
        read(&open_dir.join("opencode.jsonc")).or_else(|| read(&open_dir.join("opencode.json")))
    {
        let auth = read(&root.join(".local/share/opencode/auth.json")).unwrap_or(Value::Null);
        if let Some(providers) = config.get("provider").and_then(Value::as_object) {
            for (id, provider) in providers {
                let secret = expand(string(provider, "/options/apiKey"), env).or_else(|| {
                    auth.get(id)
                        .filter(|a| a.get("type").and_then(Value::as_str) == Some("api"))
                        .and_then(|a| string(a, "/key"))
                });
                let models = provider
                    .get("models")
                    .and_then(Value::as_object)
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default();
                let npm = string(provider, "/npm").unwrap_or_default();
                let protocol = if npm.contains("anthropic") {
                    ApiProtocol::Anthropic
                } else if npm.contains("google") {
                    ApiProtocol::Gemini
                } else if npm == "@ai-sdk/openai" {
                    ApiProtocol::OpenAiResponses
                } else {
                    ApiProtocol::OpenAiChat
                };
                add(
                    &mut scan,
                    "openCode",
                    format!("openCode:{id}"),
                    format!(
                        "OpenCode · {}",
                        string(provider, "/name").unwrap_or_else(|| id.clone())
                    ),
                    string(provider, "/options/baseURL").unwrap_or_default(),
                    protocol,
                    secret,
                    models,
                    AuthKind::ApiKey,
                    false,
                );
            }
        }
    }
    for (runtime, folder, name) in [
        ("geminiCli", ".gemini", "Gemini CLI"),
        ("qwenCode", ".qwen", "Qwen Code"),
    ] {
        if let Some(config) = read(&root.join(folder).join("settings.json")) {
            let google = runtime == "geminiCli";
            let secret = if google {
                env("GEMINI_API_KEY").or_else(|| env("GOOGLE_API_KEY"))
            } else {
                env("OPENAI_API_KEY").or_else(|| string(&config, "/security/auth/apiKey"))
            };
            let base = if google {
                env("GOOGLE_GEMINI_BASE_URL")
                    .unwrap_or_else(|| "https://generativelanguage.googleapis.com/v1beta".into())
            } else {
                env("OPENAI_BASE_URL")
                    .or_else(|| string(&config, "/security/auth/baseUrl"))
                    .unwrap_or_default()
            };
            let models = string(&config, "/model/name").into_iter().collect();
            add(
                &mut scan,
                runtime,
                format!("{runtime}:default"),
                format!("{name} · 当前配置"),
                base,
                if google {
                    ApiProtocol::Gemini
                } else {
                    ApiProtocol::OpenAiChat
                },
                secret,
                models,
                AuthKind::ApiKey,
                false,
            );
        }
    }
    kimi::scan(root, env, &mut scan);
    formats::scan(root, env, &mut scan);
    scan
}
