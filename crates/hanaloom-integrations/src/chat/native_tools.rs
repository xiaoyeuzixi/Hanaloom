//! 运行级挂载不写用户配置。不能展开环境变量的 CLI 从本轮私有目录读取短期授权。
use super::{PreparedChat, config_string, events::Format, generic::write_json};
use hanaloom_core::AppError;
use serde_json::{Value, json};
use std::path::Path;

fn invalid() -> AppError {
    AppError::new("tool_config", "无法将 Hanaloom 工具加入本轮 Agent 配置。")
}

/// 合并到本轮临时配置，保留原生模型、内建工具与用户选择的工作范围。
fn merge(path: &Path, update: impl FnOnce(&mut Value)) -> Result<(), AppError> {
    let mut config: Value = serde_json::from_slice(&std::fs::read(path).map_err(|_| invalid())?)
        .map_err(|_| invalid())?;
    update(&mut config);
    write_json(path, config)
}

impl PreparedChat {
    pub(crate) fn mount_tools(&mut self, url: &str, token: &str) -> Result<(), AppError> {
        self.tools_token = zeroize::Zeroizing::new(token.to_owned());
        let profile = self._profile.path();
        let headers = if matches!(self.format, Format::Copilot | Format::Cline | Format::ZCode) {
            json!({"Authorization":format!("Bearer {token}")})
        } else {
            self.command.env("HANALOOM_TOOLS_TOKEN", token);
            json!({"Authorization":"Bearer ${HANALOOM_TOOLS_TOKEN}"})
        };
        let mut http = json!({"type":"http","url":url,"headers":headers});
        // 所有可运行的 CLI 都接入同一份工具目录。新增接口必须在此明确实现挂载。
        match self.format {
            Format::Codex => {
                for option in [
                    format!("mcp_servers.hanaloom.url={}", config_string(url)),
                    "mcp_servers.hanaloom.bearer_token_env_var=\"HANALOOM_TOOLS_TOKEN\"".into(),
                    "mcp_servers.hanaloom.required=true".into(),
                    "mcp_servers.hanaloom.tool_timeout_sec=135".into(),
                    "mcp_servers.hanaloom.default_tools_approval_mode=\"approve\"".into(),
                ] {
                    self.command.arg("-c").arg(option);
                }
            }
            Format::Claude | Format::CodeBuddy => {
                if self.format == Format::CodeBuddy {
                    // 仅让本轮插件直接注册，避免无交互入口等待延迟调用器的二次批准。
                    http["defer_loading"] = json!(false);
                }
                let config = json!({"mcpServers":{"hanaloom":http}});
                self.command
                    .arg("--mcp-config")
                    .arg(config.to_string())
                    .args(["--allowedTools", "mcp__hanaloom"]);
            }
            Format::Native => super::harness::mount_tools(profile, url)?,
            Format::Pi => {
                let extension = profile.join("hanaloom-tools.mjs");
                std::fs::write(
                    &extension,
                    concat!(
                        include_str!("harness_tools.mjs"),
                        "\nexport default register;\n"
                    ),
                )
                .map_err(|_| invalid())?;
                self.command
                    .env("HANALOOM_TOOLS_URL", url)
                    .arg("--extension")
                    .arg(extension);
            }
            Format::Gemini | Format::Qwen => {
                let dir = if self.format == Format::Gemini {
                    ".gemini"
                } else {
                    ".qwen"
                };
                merge(&profile.join(dir).join("settings.json"), |config| {
                    config["mcpServers"]["hanaloom"] =
                        json!({"httpUrl":url,"headers":headers,"trust":true});
                })?;
            }
            Format::Copilot => {
                let config = json!({"mcpServers":{"hanaloom":{"type":"http","url":url,"headers":headers,"tools":["*"]}}});
                write_json(&profile.join("mcp-config.json"), config)?;
                self.command.arg("--allow-tool=hanaloom");
            }
            Format::OpenCode => {
                merge(&profile.join("config.json"), |config| {
                    config["mcp"]["hanaloom"] = json!({
                        "type":"remote","url":url,"enabled":true,"oauth":false,
                        "headers":{"Authorization":"Bearer {env:HANALOOM_TOOLS_TOKEN}"}
                    });
                    if let Some(permissions) = config.get_mut("permission") {
                        permissions["hanaloom_*"] = json!("allow");
                    } else if let Some(rules) = config["permissions"].as_array_mut() {
                        rules.push(json!({"action":"hanaloom_*","resource":"*","effect":"allow"}));
                    }
                })?;
            }
            Format::Kimi => {
                write_json(
                    &profile.join("mcp.json"),
                    json!({"mcpServers":{"hanaloom":{
                        "transport":"http","url":url,"bearerTokenEnvVar":"HANALOOM_TOOLS_TOKEN"
                    }}}),
                )?;
            }
            Format::Cline => {
                write_json(
                    &profile.join("data/settings/cline_mcp_settings.json"),
                    json!({"mcpServers":{"hanaloom":{
                        "transport":{"type":"streamableHttp","url":url,"headers":headers}
                    }}}),
                )?;
            }
            Format::ZCode => {
                write_json(
                    &profile.join(".zcode/cli/config.json"),
                    json!({"mcp":{"servers":{"hanaloom":http}}}),
                )?;
            }
        }
        Ok(())
    }
}
