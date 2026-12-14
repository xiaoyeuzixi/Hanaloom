use super::{NativeCandidate, Scan, add, expand, read, string};
use hanaloom_core::{ApiProtocol, AuthKind};
use serde_json::Value;
use std::path::Path;

fn protocol(api: &str) -> Option<ApiProtocol> {
    match api {
        "openai-completions" | "openai-compatible" | "openai" => Some(ApiProtocol::OpenAiChat),
        "openai-responses" => Some(ApiProtocol::OpenAiResponses),
        "anthropic-messages" | "anthropic" => Some(ApiProtocol::Anthropic),
        "google-generative-ai" | "gemini" => Some(ApiProtocol::Gemini),
        _ => None,
    }
}

fn credential(
    value: Option<String>,
    env: &dyn Fn(&str) -> Option<String>,
) -> (Option<String>, bool) {
    let blocked = value.as_ref().is_some_and(|v| v.starts_with('!'));
    if blocked {
        return (None, true);
    }
    let value = value.and_then(|v| {
        if v.starts_with('$') && !v.starts_with("${") {
            env(&v[1..])
        } else {
            expand(Some(v), env)
        }
    });
    (value, false)
}

pub(super) fn scan(root: &Path, env: &dyn Fn(&str) -> Option<String>, scan: &mut Scan) {
    qwen(root, env, scan);
    pi(root, env, scan);
    super::zcode::scan(root, env, scan);
    harness(root, env, scan);
}

fn qwen(root: &Path, env: &dyn Fn(&str) -> Option<String>, scan: &mut Scan) {
    let Some(config) = read(&root.join(".qwen/settings.json")) else {
        return;
    };
    let Some(groups) = config.get("modelProviders").and_then(Value::as_object) else {
        return;
    };
    for (api, models) in groups {
        let Some(protocol) = protocol(api) else {
            continue;
        };
        for model in models.as_array().into_iter().flatten().take(5000) {
            let Some(id) = string(model, "/id") else {
                continue;
            };
            let key = string(model, "/envKey").and_then(|k| {
                env(&k).or_else(|| config.get("env")?.get(&k)?.as_str().map(String::from))
            });
            add(
                scan,
                "qwenCode",
                format!("qwenCode:{api}:{id}"),
                format!(
                    "Qwen Code · {}",
                    string(model, "/name").unwrap_or(id.clone())
                ),
                string(model, "/baseUrl").unwrap_or_default(),
                protocol.clone(),
                key,
                vec![id],
                AuthKind::ApiKey,
                false,
            );
        }
    }
}

/// Pi 和 Harness 的 Pi 插件共用模型清单格式，认证方式与当前型号仍分别处理。
fn pi_models(provider: &Value) -> Vec<String> {
    let mut models: Vec<_> = provider
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| string(m, "/id"))
        .collect();
    if let Some(overrides) = provider.get("modelOverrides").and_then(Value::as_object) {
        models.extend(overrides.keys().cloned());
    }
    models
}

fn pi(root: &Path, env: &dyn Fn(&str) -> Option<String>, scan: &mut Scan) {
    let Some(config) = read(&root.join(".pi/agent/models.json")) else {
        return;
    };
    let auth = read(&root.join(".pi/agent/auth.json")).unwrap_or(Value::Null);
    let Some(providers) = config.get("providers").and_then(Value::as_object) else {
        return;
    };
    for (id, provider) in providers {
        let Some(protocol) = string(provider, "/api").and_then(|a| protocol(&a)) else {
            continue;
        };
        let (key, blocked) = credential(
            string(provider, "/apiKey").or_else(|| {
                auth.get(id)
                    .filter(|a| a.get("type").and_then(Value::as_str) == Some("api_key"))
                    .and_then(|a| string(a, "/key"))
            }),
            env,
        );
        add(
            scan,
            "pi",
            format!("pi:{id}"),
            format!("Pi · {id}"),
            string(provider, "/baseUrl").unwrap_or_default(),
            protocol,
            key,
            pi_models(provider),
            AuthKind::ApiKey,
            blocked,
        );
    }
}

pub(super) fn legacy_zcode(path: &Path, env: &dyn Fn(&str) -> Option<String>, scan: &mut Scan) {
    let Some(config) = read(path) else {
        return;
    };
    let Some(providers) = config.get("provider").and_then(Value::as_object) else {
        return;
    };
    for (id, provider) in providers {
        if provider.get("enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let kind = string(provider, "/kind").unwrap_or_default();
        let Some(protocol) = (if kind == "openai" {
            Some(ApiProtocol::OpenAiResponses)
        } else {
            protocol(&kind)
        }) else {
            continue;
        };
        let (key, blocked) = credential(string(provider, "/options/apiKey"), env);
        let deleted = provider
            .pointer("/zcode/deletedModels")
            .and_then(Value::as_array);
        let models = provider
            .get("models")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|m| m.keys())
            .filter(|id| {
                !deleted.is_some_and(|d| d.iter().any(|v| v.as_str() == Some(id.as_str())))
            })
            .cloned()
            .collect();
        add(
            scan,
            "zCode",
            format!("zCode:{id}"),
            format!(
                "ZCode · {}",
                string(provider, "/name").unwrap_or(id.clone())
            ),
            string(provider, "/options/baseURL").unwrap_or_default(),
            protocol,
            key,
            models,
            AuthKind::ApiKey,
            blocked,
        );
    }
}

fn harness(root: &Path, env: &dyn Fn(&str) -> Option<String>, scan: &mut Scan) {
    let home = env("DSH_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join(".dsh"));
    let credentials = read(&home.join(".credentials.yaml")).unwrap_or(Value::Null);
    let mut profiles = vec![home.clone()];
    if let Ok(entries) = std::fs::read_dir(home.join("profiles")) {
        let mut paths: Vec<_> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        paths.sort();
        profiles.extend(paths.into_iter().take(32));
    }
    for profile in profiles {
        let name = if profile == home {
            "default"
        } else {
            profile
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("profile")
        };
        let mut plugins = std::collections::BTreeMap::<String, Value>::new();
        for path in [
            profile.join("cordis.yml"),
            profile.join("cordis.patch.yml"),
            home.join("cordis.patch.yml"),
        ] {
            if let Some(Value::Array(entries)) = read(&path) {
                for entry in entries {
                    if let Some(id) = string(&entry, "/id") {
                        if let Some(existing) = plugins.get_mut(&id) {
                            merge_patch(existing, entry);
                        } else {
                            plugins.insert(id, entry);
                        }
                    }
                }
            }
        }
        let current = plugins.values().find(|e| {
            (string(e, "/name").as_deref() == Some("@deepseek-ai/dsh-agent-default-model")
                || string(e, "/id").as_deref() == Some("agent-default-model"))
                && e.get("disabled").and_then(Value::as_bool) != Some(true)
        });
        let current_provider = current.and_then(|v| string(v, "/config/provider"));
        let current_model = current.and_then(|v| string(v, "/config/model"));
        for plugin in plugins.values().filter(|e| {
            (string(e, "/name").as_deref() == Some("@deepseek-ai/dsh-llm-pi-ai")
                || string(e, "/id").as_deref() == Some("llm-pi-ai"))
                && e.get("disabled").and_then(Value::as_bool) != Some(true)
        }) {
            let Some(providers) = plugin
                .pointer("/config/providers")
                .and_then(Value::as_object)
            else {
                continue;
            };
            for (id, provider) in providers {
                let Some(protocol) = string(provider, "/api").and_then(|a| protocol(&a)) else {
                    continue;
                };
                let key = string(provider, "/apiKeyEnv").and_then(|k| {
                    credentials
                        .get("refs")
                        .and_then(|r| r.get(&k))
                        .and_then(Value::as_str)
                        .map(String::from)
                        .or_else(|| env(&k))
                });
                let mut models = pi_models(provider);
                if current_provider.as_ref() == Some(id) {
                    models.extend(current_model.clone());
                }
                add(
                    scan,
                    "deepSeekHarness",
                    format!("deepSeekHarness:{name}:{id}"),
                    format!(
                        "DeepSeek Harness · {name} · {}",
                        string(provider, "/displayName").unwrap_or(id.clone())
                    ),
                    string(provider, "/baseURL").unwrap_or_default(),
                    protocol,
                    key,
                    models,
                    AuthKind::ApiKey,
                    false,
                );
                if current_provider.as_ref() == Some(id)
                    && let Some(candidate) = scan.profiles.last_mut()
                {
                    candidate.current_model = current_model.clone();
                }
                if let Some(candidate) = scan.profiles.last_mut() {
                    for model in provider
                        .get("models")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        record_model(candidate, model);
                    }
                }
            }
        }
    }
}

fn merge_patch(target: &mut Value, overlay: Value) {
    if let (Some(base), Some(patch)) = (target.as_object_mut(), overlay.as_object()) {
        for (key, value) in patch {
            if let Some(old) = base.get_mut(key) {
                merge_patch(old, value.clone());
            } else {
                base.insert(key.clone(), value.clone());
            }
        }
    } else {
        *target = overlay;
    }
}

fn record_model(candidate: &mut NativeCandidate, input: &Value) {
    let Some(id) = string(input, "/id") else {
        return;
    };
    let Some(model) = candidate.public.models.iter_mut().find(|m| m.id == id) else {
        return;
    };
    let mut metadata = serde_json::Map::new();
    for key in [
        "id",
        "name",
        "contextWindow",
        "maxTokens",
        "input",
        "reasoningEfforts",
        "compat",
    ] {
        if let Some(value) = input.get(key) {
            metadata.insert(key.into(), value.clone());
        }
    }
    model.name = string(input, "/name").unwrap_or(id.clone());
    model.capabilities.context_window = input
        .get("contextWindow")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    model.capabilities.max_output_tokens = input
        .get("maxTokens")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    model.capabilities.image_input = input
        .get("input")
        .and_then(Value::as_array)
        .map(|v| v.iter().any(|m| m.as_str() == Some("image")));
    if let Some(efforts) = input.get("reasoningEfforts").and_then(Value::as_object) {
        for (name, effort) in [
            ("low", hanaloom_core::ReasoningEffort::Low),
            ("high", hanaloom_core::ReasoningEffort::High),
            ("max", hanaloom_core::ReasoningEffort::Max),
        ] {
            if efforts.contains_key(name) {
                model.capabilities.reasoning_efforts.push(effort);
            }
        }
    }
    candidate.model_metadata.insert(id, Value::Object(metadata));
}
