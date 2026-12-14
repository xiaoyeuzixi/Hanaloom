use super::{Scan, add, formats, read, string};
use hanaloom_core::{ApiProtocol, AuthKind};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(super) fn scan(root: &Path, env: &dyn Fn(&str) -> Option<String>, scan: &mut Scan) {
    let data = env("ZCODE_DATA_BASE_DIR")
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.to_owned())
        .join(".zcode/v2");
    let explicit = env("ZCODE_PERSONAL_PROVIDER_CONFIG_FILE").filter(|v| !v.trim().is_empty());
    let personal = explicit
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| data.join("provider_config.json"));
    if !personal.exists() && explicit.is_none() {
        formats::legacy_zcode(&data.join("config.json"), env, scan);
        return;
    }
    let Some(file) = read(&personal) else { return };
    let config = &file["config"];
    let Some(providers) = config
        .pointer("/providerConfigRules/providerRules")
        .and_then(Value::as_array)
    else {
        return;
    };
    let selection = &config["defaultModelSelection"];
    let mut rules = BTreeMap::new();
    for field in ["providerModelRules", "manualProviderModelRules"] {
        for rule in config["modelConfigRules"][field]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let (Some(provider), Some(model)) =
                (rule["providerId"].as_str(), rule["modelId"].as_str())
            {
                rules
                    .entry(provider)
                    .or_insert_with(BTreeMap::new)
                    .insert(model, &rule["config"]);
            }
        }
    }
    for provider in providers {
        let Some(id) = provider["providerId"].as_str() else {
            continue;
        };
        let spec = &provider["config"];
        if provider["enabled"] == false || spec["group"] != "standard-personal" {
            continue;
        }
        let protocol = match spec.pointer("/api/type").and_then(Value::as_str) {
            Some("openai-chat-completions") => ApiProtocol::OpenAiChat,
            Some("openai-responses") => ApiProtocol::OpenAiResponses,
            Some("anthropic-messages") => ApiProtocol::Anthropic,
            _ => continue,
        };
        let overrides = rules.get(id);
        let models = spec["personalModelIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(overrides.into_iter().flat_map(|m| m.keys().copied()))
            .filter(|m| {
                !overrides
                    .and_then(|rules| rules.get(m))
                    .is_some_and(|v| v["enabled"] == false)
            })
            .map(String::from)
            .collect();
        let direct = spec.pointer("/access/type").and_then(Value::as_str) == Some("api-key");
        add(
            scan,
            "zCode",
            format!("zCode:personal:{id}"),
            format!(
                "ZCode · {}",
                provider["providerName"].as_str().unwrap_or(id)
            ),
            string(spec, "/api/baseUrl").unwrap_or_default(),
            protocol,
            direct.then(|| string(spec, "/access/apiKey")).flatten(),
            models,
            AuthKind::ApiKey,
            !direct,
        );
        let candidate = scan.profiles.last_mut().expect("刚添加的 ZCode 配置");
        for model in &mut candidate.public.models {
            if let Some(rule) = overrides.and_then(|rules| rules.get(model.id.as_str())) {
                let size = |path: &str| {
                    rule.pointer(path)
                        .and_then(Value::as_u64)
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| *n > 0)
                };
                model.capabilities.context_window = size("/properties/contextWindow");
                model.capabilities.max_output_tokens = size("/optionSpecs/maxOutputTokens/max");
                model.capabilities.image_input = rule
                    .pointer("/properties/inputFormat/supportsImage")
                    .and_then(Value::as_bool);
            }
            if selection["providerId"] == id && selection["modelId"] == model.id {
                candidate.current_model = Some(model.id.clone());
                candidate.public.model = Some(model.id.clone());
            }
        }
    }
}
