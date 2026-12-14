use hanaloom_core::{ApiProtocol, AppError, Member, PermissionMode, Provider};
use serde_json::json;
use std::{path::Path, process::Command};

fn config_error(_: impl std::fmt::Display) -> AppError {
    AppError::new("run_config", "无法准备本次独立会话配置。")
}

pub(super) fn kimi(
    command: &mut Command,
    profile: &Path,
    member: &Member,
    provider: &Provider,
    selected: &mut hanaloom_core::UsageModel,
    endpoint: &str,
) -> Result<(), AppError> {
    let protocol = match provider.protocol {
        ApiProtocol::OpenAiChat => "openai",
        ApiProtocol::OpenAiResponses => "openai_responses",
        ApiProtocol::Anthropic => "anthropic",
        ApiProtocol::Gemini => {
            return Err(AppError::new(
                "protocol_unsupported",
                "Kimi 此入口尚未适配 Gemini 协议。",
            ));
        }
    };
    let preset = selected.preset.as_ref();
    // Kimi 要求整数窗口。官方只公布长度单位时，另记实际采用的本地预算。
    let context = preset.and_then(|p| p.context_window).unwrap_or(32768);
    selected.cli_context_window = Some(context);
    let mut value = json!({
        "default_model":"hanaloom", "telemetry":false, "auto_session_title":false,
        "providers":{"hanaloom":{"type":protocol,"base_url":endpoint,"api_key_env":"HANALOOM_MODEL_KEY"}},
        "models":{"hanaloom":{"provider":"hanaloom","model":selected.model_id,"max_context_size":context}},
        "task":{"keep_alive_on_exit":false}
    });
    if preset.and_then(|p| p.image_input) == Some(true) {
        value["models"]["hanaloom"]["capabilities"] = json!(["image_in"]);
    }
    let config: toml::Value = serde_json::from_value(value).map_err(config_error)?;
    std::fs::write(
        profile.join("config.toml"),
        toml::to_string(&config).map_err(config_error)?,
    )
    .map_err(config_error)?;
    let agent = profile.join("agent.md");
    std::fs::write(
        &agent,
        format!(
            "---\nname: hanaloom\ndescription: Hanaloom session\n---\n${{base_prompt}}\n\n{}\n",
            member.prompt
        ),
    )
    .map_err(config_error)?;
    command
        .env("KIMI_CODE_HOME", profile)
        .args([
            "--model",
            "hanaloom",
            "--output-format",
            "stream-json",
            "--agent-file",
        ])
        .arg(agent);
    // Kimi 的 --prompt 已是非交互入口，和交互式的 --plan、--auto、--yolo 互斥。
    Ok(())
}

pub(super) fn cline(
    command: &mut Command,
    profile: &Path,
    member: &Member,
    model: &str,
    route: &super::router::Route,
    context: Option<u32>,
    edit: bool,
) -> Result<(), AppError> {
    let data = profile.join("data");
    let settings = data.join("settings");
    std::fs::create_dir_all(&settings).map_err(config_error)?;
    let mut provider = json!({"provider":"anthropic","model":model,"protocol":"anthropic","client":"anthropic","baseUrl":route.endpoint});
    if let Some(context) = context {
        provider["contextWindow"] = json!(context);
    }
    let config = json!({"version":1,"lastUsedProvider":"anthropic","modes":{},"providers":{"anthropic":{"settings":provider,"updatedAt":"2026-12-06T00:00:00Z","tokenSource":"manual"}}});
    std::fs::write(
        settings.join("providers.json"),
        serde_json::to_vec(&config).map_err(config_error)?,
    )
    .map_err(config_error)?;
    // Cline 会保存所解析的 key；仅给它本次回环路由令牌，真实服务凭据留在 Rust 中。
    command
        .env("ANTHROPIC_API_KEY", route.token.as_str())
        .env(
            "CLINE_PROVIDER_SETTINGS_PATH",
            settings.join("providers.json"),
        )
        .env("CLINE_NO_AUTO_UPDATE", "1")
        .arg("--config")
        .arg(profile)
        .arg("--data-dir")
        .arg(data)
        .args([
            "--json",
            "--provider",
            "anthropic",
            "--model",
            model,
            "--auto-approve",
            if member.permission == PermissionMode::Full || edit {
                "true"
            } else {
                "false"
            },
        ]);
    if member.permission != PermissionMode::Full && !edit {
        command.arg("--plan");
    }
    if !member.prompt.is_empty() {
        command.arg("--system").arg(&member.prompt);
    }
    // Cline 以是否包含空白区分命令和自然语言参数；任务正文仍经 stdin 输入。
    command.arg("Follow the task supplied on standard input.");
    Ok(())
}
