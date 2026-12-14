use hanaloom_core::{AppError, ModelCapabilities, ModelEntry, Provider, ToolInstallation};
use serde_json::{Value, json};
#[cfg(test)]
use std::time::Instant;
use std::{process::Stdio, time::Duration};

fn failure() -> AppError {
    AppError::new(
        "tool_model_catalog",
        "未能读取 Codex 模型目录，已保留已有模型。可稍后刷新。",
    )
}

/// 只执行初始化和 model/list，不创建会话、不执行任务，也不读取其他工具的目录。
pub fn discover(
    installation: &ToolInstallation,
    native_id: &str,
) -> Result<(Provider, Vec<ModelEntry>), AppError> {
    let provider_id = native_id.strip_prefix("codex:").ok_or_else(failure)?;
    if installation.runtime_id != "codex" {
        return Err(failure());
    }
    let candidate = crate::native::scan()
        .profiles
        .into_iter()
        .find(|p| p.public.id == native_id && p.public.importable)
        .ok_or_else(failure)?;
    let provider = Provider {
        id: String::new(),
        name: candidate.public.name,
        base_url: candidate.base_url,
        protocol: candidate.public.protocol,
        auth_kind: candidate.auth_kind,
        credential: hanaloom_core::CredentialRef::Native {
            id: native_id.into(),
        },
        models: vec![],
        source: "native".into(),
        tool_catalog_loaded: false,
    };
    crate::installer::verify_installation(
        installation,
        &std::sync::atomic::AtomicBool::new(false),
    )?;
    let mut command = crate::installer::tool_program(installation)?;
    let directory = tempfile::tempdir().map_err(|_| failure())?;
    command
        .args([
            "app-server",
            "-c",
            &format!("model_provider={}", toml::Value::String(provider_id.into())),
        ])
        .current_dir(directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let models = request_catalog(&mut command, provider_id, Duration::from_secs(30))?;
    // 配置可能在读取过程中改变；校验后才允许 UI/MCP 提交。
    let _ = crate::providers::resolve(&provider)?;
    Ok((provider, models))
}

fn request_catalog(
    command: &mut std::process::Command,
    provider_id: &str,
    timeout: Duration,
) -> Result<Vec<ModelEntry>, AppError> {
    with_rpc(command, timeout, |call| model_pages(call, provider_id))
}

pub(crate) type RpcCall<'a> = dyn FnMut(&str, Value) -> Result<Value, AppError> + 'a;

pub(crate) fn with_rpc<T>(
    command: &mut std::process::Command,
    timeout: Duration,
    action: impl FnOnce(&mut RpcCall<'_>) -> Result<T, AppError>,
) -> Result<T, AppError> {
    crate::stdio_rpc::run(command, timeout, 4 * 1024 * 1024, failure, |exchange| {
        let initialized = exchange.call(
            json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "hanaloom_model_catalog", "version": "0.1.0"}}}),
            1,
        )?;
        initialized.get("result").ok_or_else(failure)?;
        exchange.send(json!({"method": "initialized", "params": {}}))?;
        let mut id = 1;
        action(&mut |method, params| {
            id += 1;
            exchange
                .call(json!({"id":id, "method":method, "params":params}), id)?
                .get("result")
                .cloned()
                .ok_or_else(failure)
        })
    })
}

pub(crate) fn model_pages(
    call: &mut RpcCall<'_>,
    provider_id: &str,
) -> Result<Vec<ModelEntry>, AppError> {
    let mut models = Vec::new();
    let mut cursor = Value::Null;
    for _ in 0..50 {
        let result = call(
            "model/list",
            json!({"modelProvider":provider_id, "limit":100, "cursor":cursor, "includeHidden":false}),
        )?;
        models = crate::providers::merge(&models, parse_models(&result)?);
        if models.len() > 5000 {
            return Err(failure());
        }
        cursor = result.get("nextCursor").cloned().unwrap_or(Value::Null);
        if cursor.is_null() {
            return Ok(models);
        }
    }
    Err(failure())
}

fn parse_models(result: &Value) -> Result<Vec<ModelEntry>, AppError> {
    let mut models = Vec::new();
    for entry in result
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(failure)?
    {
        if entry.get("hidden").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let id = entry
            .get("model")
            .or_else(|| entry.get("id"))
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty() && id.len() <= 512)
            .ok_or_else(failure)?;
        let modalities = entry.get("inputModalities").and_then(Value::as_array);
        let efforts = entry
            .get("supportedReasoningEfforts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| serde_json::from_value(v.get("reasoningEffort")?.clone()).ok())
            .collect();
        models.push(ModelEntry {
            id: id.into(),
            name: entry
                .get("displayName")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .into(),
            source: "native".into(),
            capabilities: ModelCapabilities {
                context_window: None,
                max_output_tokens: None,
                image_input: modalities.map(|m| m.iter().any(|v| v.as_str() == Some("image"))),
                reasoning_efforts: efforts,
            },
        });
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(script: &str) -> std::process::Command {
        let mut command = crate::installer::process(&crate::installer::node_path().unwrap());
        command
            .args(["-e", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command
    }

    #[test]
    fn protocol_initializes_before_paginating_and_ignores_notifications() {
        let script = r#"
          const assert = require('node:assert/strict');
          let phase = 0;
          require('node:readline').createInterface({input:process.stdin}).on('line', line => {
            const request = JSON.parse(line);
            const reply = result => console.log(JSON.stringify({id:request.id,result}));
            if (phase === 0) {
              assert.equal(request.method,'initialize'); phase++; reply({});
            } else if (phase === 1) {
              assert.equal(request.method,'initialized'); phase++;
            } else {
              assert.equal(request.method,'model/list');
              assert.equal(request.params.modelProvider,'fixture');
              assert.equal(request.params.cursor, phase === 2 ? null : 'next');
              console.log(JSON.stringify({method:'notification'}));
              reply({data:[{model:phase === 2 ? 'first' : 'second'}],nextCursor:phase++ === 2 ? 'next' : null});
            }
          });
        "#;
        let models =
            request_catalog(&mut fixture(script), "fixture", Duration::from_secs(5)).unwrap();
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["first", "second"]
        );
    }

    #[test]
    fn notifications_cannot_extend_catalog_deadline() {
        let mut command = fixture(
            "process.stdin.resume();setInterval(()=>console.log(JSON.stringify({method:'notice'})),5);",
        );
        let began = Instant::now();
        assert!(request_catalog(&mut command, "fixture", Duration::from_millis(300)).is_err());
        assert!(began.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn catalog_uses_tool_model_ids_and_declared_capabilities() {
        let models = parse_models(&json!({"data": [
            {"id":"row-id", "model":"custom-codex", "displayName":"自定义型号", "inputModalities":["text"], "supportedReasoningEfforts":[{"reasoningEffort":"high"},{"reasoningEffort":"unknown"}]},
            {"model":"hidden", "hidden":true}, {"model":"unknown-capabilities"}
        ]})).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "custom-codex");
        assert_eq!(models[0].capabilities.image_input, Some(false));
        assert_eq!(
            models[0].capabilities.reasoning_efforts,
            [hanaloom_core::ReasoningEffort::High]
        );
        assert_eq!(models[1].capabilities.image_input, None);
        assert!(parse_models(&json!({"data":[{"model":""}]})).is_err());
    }
}
