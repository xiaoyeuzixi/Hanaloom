use super::{PreparedChat, events::Format};
use hanaloom_core::{
    ApiProtocol, AppError, Member, PermissionMode, Provider, ReasoningEffort, ToolInstallation,
};
use serde_json::{Value, json};
use std::path::Path;
#[cfg(windows)]
use {
    std::os::windows::process::CommandExt,
    windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW},
};

pub(super) fn write_json(path: &Path, value: Value) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| config_error())?;
    }
    std::fs::write(
        path,
        serde_json::to_vec(&value).map_err(|_| config_error())?,
    )
    .map_err(|_| config_error())
}
fn config_error() -> AppError {
    AppError::new("run_config", "无法准备本次独立会话配置。")
}

pub(super) fn build(
    installation: &ToolInstallation,
    member: &Member,
    project: Option<&Path>,
    directory: &Path,
    provider: &Provider,
    mut resolved_model: hanaloom_core::UsageModel,
    network: bool,
) -> Result<PreparedChat, AppError> {
    let model = resolved_model.model_id.as_str();
    let runtime = member.runtime.0.as_str();
    let format = hanaloom_core::agent_adapter(runtime)
        .ok_or_else(|| AppError::new("adapter_pending", "此工具尚未提供执行适配。"))?;
    if member.reasoning != ReasoningEffort::OfficialDefault
        && !matches!(runtime, "pi" | "claudeCode" | "copilotCli")
    {
        return Err(AppError::new(
            "reasoning_unsupported",
            "此工具的思考档位映射尚未验证，请先选择默认；不会忽略你的选择。",
        ));
    }
    let mut command = crate::installer::tool_program(installation)?;
    let secret = crate::providers::resolve(provider)?;
    let upstream_endpoint = crate::http::normalize_url(&provider.base_url)?;
    let max_effort =
        matches!(runtime, "pi" | "copilotCli") && member.reasoning == ReasoningEffort::Max;
    if max_effort && provider.protocol == ApiProtocol::Gemini {
        return Err(AppError::new(
            "reasoning_unsupported",
            "当前 Gemini 协议没有 max 参数。",
        ));
    }
    let downstream = if runtime == "geminiCli" {
        ApiProtocol::Gemini
    } else if matches!(runtime, "cline" | "zCode" | "claudeCode")
        || (runtime == "copilotCli" && provider.protocol == ApiProtocol::OpenAiChat)
    {
        ApiProtocol::Anthropic
    } else {
        provider.protocol.clone()
    };
    // 终端和原生插件可以启动子进程。只把本次路由令牌交给 CLI，服务凭据留在 Rust。
    let route = super::router::Route::start(provider, model, downstream, max_effort)?;
    let endpoint = route.endpoint.as_str();
    let key = route.token.as_str();
    std::fs::create_dir_all(directory).map_err(|_| config_error())?;
    let profile = super::RunProfile::new(directory, "agent-").map_err(|_| config_error())?;
    #[cfg(windows)]
    let profile = {
        let mut profile = profile;
        if member.permission != PermissionMode::Full {
            profile.restrict()?;
        }
        profile
    };
    let scratch = profile.path().join("workspace");
    std::fs::create_dir(&scratch).map_err(|_| config_error())?;
    let workdir = project.unwrap_or(&scratch);
    if !workdir.is_dir() {
        return Err(AppError::new("project_missing", "项目目录不存在。"));
    }
    let full = member.permission == PermissionMode::Full;
    let edit = member.permission == PermissionMode::Workspace && cfg!(windows);
    super::isolation::apply_chat(&mut command, profile.path())?;
    command
        .current_dir(workdir)
        .env("HANALOOM_MODEL_KEY", key)
        .env("NO_COLOR", "1")
        .env("CI", "1");
    let preset = resolved_model.preset.as_ref();
    let context = preset.and_then(|p| p.context_window);
    let image_input = preset.and_then(|p| p.image_input);
    if matches!(runtime, "pi" | "qwenCode" | "cline") {
        resolved_model.cli_context_window = context;
    }
    if preset.is_some_and(|p| {
        matches!(
            p.context_source,
            Some(hanaloom_core::CapabilitySource::User)
        )
    }) && !matches!(runtime, "pi" | "qwenCode" | "kimiCode" | "cline")
    {
        return Err(AppError::new(
            "context_unsupported",
            "此工具尚未适配上下文覆盖，请在模型设置中恢复默认后重试。",
        ));
    }
    let api = match provider.protocol {
        ApiProtocol::OpenAiChat => "openai-completions",
        ApiProtocol::OpenAiResponses => "openai-responses",
        ApiProtocol::Anthropic => "anthropic-messages",
        ApiProtocol::Gemini => "google-generative-ai",
    };
    match format {
        Format::Gemini => {
            let mut settings = json!({
                "security":{"auth":{"selectedType":"gemini-api-key"}},
                "general":{"enableAutoUpdate":false,"enableAutoUpdateNotification":false},
                "telemetry":{"enabled":false},"hooksConfig":{"enabled":false},
                "model":{"name":model},"mcpServers":{}
            });
            let read_only = member.permission == PermissionMode::ReadOnly;
            if read_only && !cfg!(windows) {
                // 项目作为读取来源，CLI 的受信任工作目录限于本次临时目录。
                settings["tools"] =
                    json!({"core":["read_file","list_directory","grep_search","glob"]});
                command.current_dir(&scratch);
                if project.is_some() {
                    if workdir.to_string_lossy().contains(',') {
                        return Err(AppError::new(
                            "gemini_project_path",
                            "Gemini CLI 只读项目路径不能包含逗号。",
                        ));
                    }
                    command.arg("--include-directories").arg(workdir);
                }
            }
            if !network {
                settings["tools"]["exclude"] = json!(["google_web_search", "web_fetch"]);
            }
            write_json(&profile.path().join(".gemini/settings.json"), settings)?;
            command
                .env("GEMINI_CLI_HOME", profile.path())
                .env("GEMINI_CLI_NO_RELAUNCH", "true")
                .env("GEMINI_API_KEY", key)
                .env("GOOGLE_GEMINI_BASE_URL", endpoint)
                .env("GEMINI_TELEMETRY_ENABLED", "false")
                .args([
                    "-p",
                    "请处理标准输入中的本轮任务。",
                    "--output-format",
                    "stream-json",
                    "--model",
                    model,
                ]);
            command.env("GEMINI_CLI_TRUST_WORKSPACE", "true");
            if full {
                command.arg("--yolo");
            } else if edit {
                command.args([
                    "--approval-mode",
                    "auto_edit",
                    "--allowed-tools=run_shell_command",
                ]);
            } else if read_only {
                command.args(["--approval-mode", "plan"]);
                #[cfg(windows)]
                if project.is_none() && matches!(installation.version.as_str(), "0.70.0" | "0.72.0")
                {
                    // 独立的只读会话由宿主负责退出，直接进入已核对版本的 Gemini 主进程。
                    // CLI 集中启动时给窗口和浏览器留出响应时间。
                    command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
                }
            }
        }
        Format::ZCode => {
            let config = profile.path().join(".zcode/v2/provider_config.json");
            write_json(
                &config,
                json!({"schemaVersion":1,"config":{
                    "providerConfigRules":{"providerRules":[{"providerId":"hanaloom","providerName":"Hanaloom","config":{
                        "group":"standard-personal","access":{"type":"api-key","apiKey":route.token.as_str()},
                        "api":{"type":"anthropic-messages","baseUrl":route.endpoint},
                        "personalModelIds":[model]}}]},
                    "modelConfigRules":{"providerModelRules":[],"manualProviderModelRules":[]},
                    "defaultModelSelection":{"providerId":"hanaloom","modelId":model}
                }}),
            )?;
            command
                .env("ZCODE_DATA_BASE_DIR", profile.path())
                .env("ZCODE_PERSONAL_PROVIDER_CONFIG_FILE", config)
                .args([
                    "--output-format",
                    "stream-json",
                    "--no-color",
                    "--mode",
                    if full {
                        "yolo"
                    } else if edit {
                        // 非交互执行仍保留高风险命令确认，写入范围另外由 Windows 宿主约束。
                        "guarded"
                    } else {
                        "plan"
                    },
                ]);
            if !network {
                command.args(["--disallowed-tools", "WebFetch,WebSearch"]);
            }
        }
        Format::Kimi => {
            super::additional::kimi(
                &mut command,
                profile.path(),
                member,
                provider,
                &mut resolved_model,
                endpoint,
            )?;
        }
        Format::Cline => {
            super::additional::cline(
                &mut command,
                profile.path(),
                member,
                model,
                &route,
                context,
                edit,
            )?;
        }
        Format::Pi => {
            let mut definition = json!({"id":model});
            if let Some(images) = image_input {
                definition["input"] = if images {
                    json!(["text", "image"])
                } else {
                    json!(["text"])
                };
            }
            if let Some(context) = context {
                definition["contextWindow"] = json!(context);
            }
            // Pi 1.x 将无前缀的值视为字面密钥，旧版按环境变量名查找。
            let key_ref =
                if semver::Version::parse(&installation.version).is_ok_and(|v| v.major >= 1) {
                    "$HANALOOM_MODEL_KEY"
                } else {
                    "HANALOOM_MODEL_KEY"
                };
            write_json(
                &profile.path().join("models.json"),
                json!({"providers":{"hanaloom":{"baseUrl":endpoint,"api":api,"apiKey":key_ref,"models":[definition]}}}),
            )?;
            command
                .env("PI_CODING_AGENT_DIR", profile.path())
                .args(["--print", "--mode", "json", "--no-session", "--model"])
                .arg(format!("hanaloom/{model}"));
            if member.permission == PermissionMode::ReadOnly && !cfg!(windows) {
                command.args(["--tools", "read,grep,find,ls"]);
            }
            if !member.prompt.is_empty() {
                command.arg("--append-system-prompt").arg(&member.prompt);
            }
            if member.reasoning != ReasoningEffort::OfficialDefault {
                command.arg("--thinking").arg(effort(&member.reasoning)?);
            }
        }
        Format::Qwen => {
            command.env("QWEN_CODE_NO_RELAUNCH", "true");
            let auth = match provider.protocol {
                ApiProtocol::Anthropic => "anthropic",
                ApiProtocol::Gemini => "gemini",
                _ => "openai",
            };
            let mut definition =
                json!({"id":model,"envKey":"HANALOOM_MODEL_KEY","baseUrl":endpoint});
            if provider.protocol == ApiProtocol::OpenAiResponses {
                definition["wireApi"] = json!("responses");
            }
            if let Some(context) = context {
                definition["generationConfig"]["contextWindowSize"] = json!(context);
            }
            write_json(
                &profile.path().join(".qwen/settings.json"),
                json!({"modelProviders":{auth:[definition]},"security":{"auth":{"selectedType":auth}},"model":{"name":model},"telemetry":{"enabled":false}}),
            )?;
            command.args([
                "-p",
                "请处理标准输入中的本轮任务。",
                "--output-format",
                "stream-json",
                "--model",
                model,
                "--approval-mode",
                if full {
                    "yolo"
                } else if edit {
                    "auto-edit"
                } else {
                    "plan"
                },
            ]);
            if edit {
                command.arg("--allowed-tools=run_shell_command");
            }
            if !network {
                command.arg("--exclude-tools=web_fetch,web_search");
            }
            if !member.prompt.is_empty() {
                command.arg("--append-system-prompt").arg(&member.prompt);
            }
        }
        Format::Claude => {
            super::claude::configure(&mut command, &member.permission, network);
            // 本轮回环路由持有真实凭据，编辑工具与 PowerShell 只继承随运行销毁的令牌。
            command
                .env("CLAUDE_CONFIG_DIR", profile.path())
                .env("ANTHROPIC_BASE_URL", route.endpoint.trim_end_matches("/v1"))
                .env("ANTHROPIC_API_KEY", route.token.as_str())
                .env("ANTHROPIC_DEFAULT_HAIKU_MODEL", model)
                .env("ANTHROPIC_DEFAULT_SONNET_MODEL", model)
                .env("ANTHROPIC_DEFAULT_OPUS_MODEL", model)
                .env("DISABLE_AUTOUPDATER", "1")
                .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
                .args([
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--no-session-persistence",
                    "--setting-sources",
                    "",
                    "--model",
                    model,
                    "--strict-mcp-config",
                ]);
            if !member.prompt.is_empty() {
                command.arg("--append-system-prompt").arg(&member.prompt);
            }
            if member.reasoning != ReasoningEffort::OfficialDefault {
                command.arg("--effort").arg(match member.reasoning {
                    ReasoningEffort::Xhigh | ReasoningEffort::Max => "max",
                    _ => effort(&member.reasoning)?,
                });
            }
        }
        Format::CodeBuddy => {
            if provider.protocol != ApiProtocol::OpenAiChat {
                return Err(AppError::new(
                    "protocol_unsupported",
                    "CodeBuddy 自定义模型需要 Chat Completions 连接。",
                ));
            }
            write_json(
                &profile.path().join(".codebuddy/models.json"),
                json!({"models":[{"id":model,"name":model,"vendor":"hanaloom","apiKey":"${HANALOOM_MODEL_KEY}","url":format!("{endpoint}/chat/completions"),"supportsToolCall":true}],"availableModels":[model]}),
            )?;
            command
                .env("CODEBUDDY_CONFIG_DIR", profile.path().join(".codebuddy"))
                .env("CODEBUDDY_API_KEY", key)
                .env("CODEBUDDY_BASE_URL", endpoint)
                .args([
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--model",
                    model,
                ]);
            if full {
                command.arg("--dangerously-skip-permissions");
            } else if edit {
                // 一次性写入批准项。重复传 --allowedTools 会让后挂载的插件覆盖终端。
                write_json(
                    &profile.path().join(".codebuddy/settings.json"),
                    json!({
                        "permissions":{"allow":[if cfg!(windows) {"PowerShell"} else {"Bash"}]}
                    }),
                )?;
                command.args([
                    "--permission-mode",
                    "acceptEdits",
                    "--setting-sources",
                    "user",
                ]);
            } else {
                command.args(["--permission-mode", "plan", "--setting-sources", "user"]);
            }
            super::claude::exclude_tools(&mut command, network);
            if !member.prompt.is_empty() {
                command.arg("--append-system-prompt").arg(&member.prompt);
            }
        }
        Format::Copilot => {
            if provider.protocol == ApiProtocol::Gemini {
                return Err(AppError::new(
                    "protocol_unsupported",
                    "Copilot 的此入口不支持 Gemini 协议。",
                ));
            }
            // 兼容路由先校验完整工具调用，再交给 Copilot 的 Messages 入口。
            // 使用本轮协议，不能把上游 Chat 协议误报给已转接的 CLI。
            let protocol = &route.downstream;
            command
                .env("COPILOT_HOME", profile.path())
                .env("COPILOT_CONFIG_DIR", profile.path())
                .env(
                    "COPILOT_PROVIDER_BASE_URL",
                    if *protocol == ApiProtocol::Anthropic {
                        endpoint.trim_end_matches("/v1")
                    } else {
                        endpoint
                    },
                )
                .env("COPILOT_PROVIDER_API_KEY", key)
                .env(
                    "COPILOT_PROVIDER_TYPE",
                    if *protocol == ApiProtocol::Anthropic {
                        "anthropic"
                    } else {
                        "openai"
                    },
                )
                .env(
                    "COPILOT_PROVIDER_WIRE_API",
                    if *protocol == ApiProtocol::OpenAiResponses {
                        "responses"
                    } else {
                        "completions"
                    },
                )
                .args([
                    "--output-format",
                    "json",
                    "--model",
                    model,
                    "--no-auto-update",
                    "--no-ask-user",
                    "--disable-client-telemetry",
                    "--secret-env-vars",
                    "HANALOOM_MODEL_KEY,COPILOT_PROVIDER_API_KEY,HANALOOM_TOOLS_TOKEN",
                ]);
            command.args(copilot_permission_args(&member.permission, edit));
            if !network {
                command.arg("--deny-tool=url");
            }
            if member.reasoning != ReasoningEffort::OfficialDefault {
                command
                    .arg("--reasoning-effort")
                    .arg(effort(&member.reasoning)?);
            }
        }
        Format::OpenCode => {
            if !matches!(
                provider.protocol,
                ApiProtocol::OpenAiChat | ApiProtocol::OpenAiResponses
            ) {
                return Err(AppError::new(
                    "protocol_unsupported",
                    "此入口需要 OpenAI 兼容连接。",
                ));
            }
            let permission = open_code_permissions(full, edit, network);
            let modern = runtime == "openCode"
                && semver::Version::parse(&installation.version).is_ok_and(|v| v.major >= 2);
            let mut config = if modern {
                json!({"model":format!("hanaloom/{model}"),"providers":{"hanaloom":{"name":"Hanaloom","env":["HANALOOM_MODEL_KEY"],"package":if provider.protocol == ApiProtocol::OpenAiResponses {"@opencode/ai/providers/openai"} else {"@opencode/ai/providers/openai-compatible"},"settings":{"baseURL":endpoint,"apiKey":"{env:HANALOOM_MODEL_KEY}"},"models":{model:{"name":model}}}},"permissions":[{"action":"*","resource":"*","effect":if full {"allow"} else {"deny"}}],"update":"disable"})
            } else {
                json!({"model":format!("hanaloom/{model}"),"provider":{"hanaloom":{"name":"Hanaloom","npm":if provider.protocol == ApiProtocol::OpenAiResponses {"@ai-sdk/openai"} else {"@ai-sdk/openai-compatible"},"options":{"baseURL":endpoint,"apiKey":"{env:HANALOOM_MODEL_KEY}"},"models":{model:{"name":model}}}},"permission":permission})
            };
            // 独立命名 Agent 的提示词仅作用于本次启动，不写入项目或用户配置。
            if modern {
                config["agents"]["hanaloom"] = json!({"system":member.prompt,"mode":"primary"});
                config["permissions"] = json!(permission.as_object().ok_or_else(config_error)?
                    .iter().map(|(action,effect)| json!({"action":action,"resource":"*","effect":effect})).collect::<Vec<_>>());
            } else {
                config["agent"]["hanaloom"] = json!({"prompt":member.prompt,"mode":"primary"});
            }
            let path = profile.path().join("config.json");
            write_json(&path, config)?;
            command
                .env(
                    if runtime == "kilo" {
                        "KILO_CONFIG"
                    } else {
                        "OPENCODE_CONFIG"
                    },
                    path,
                )
                .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
                .env("KILO_DISABLE_AUTOUPDATE", "true")
                .args(["run", "--format", "json", "--agent", "hanaloom", "--model"])
                .arg(format!("hanaloom/{model}"));
            if modern {
                command.arg("--standalone");
            }
        }
        Format::Codex | Format::Native => unreachable!("独立启动入口在 prepare_runtime 中处理"),
    };
    Ok(PreparedChat {
        workspace_sandbox: (cfg!(windows) && !full).then(|| member.permission.clone()),
        prompt_prefix: match runtime {
            "copilotCli" | "geminiCli" | "zCode" => member.prompt.clone(),
            _ => String::new(),
        },
        prompt_argument: matches!(runtime, "kimiCode" | "zCode").then_some("--prompt"),
        route: Some(route),
        ..PreparedChat::new(
            installation,
            command,
            profile,
            secret,
            upstream_endpoint,
            format,
            resolved_model,
        )
    })
}

fn open_code_permissions(full: bool, edit: bool, network: bool) -> Value {
    let mut value = if full || edit {
        json!({"*":"allow"})
    } else {
        json!({"*":"deny","read":"allow","list":"allow","grep":"allow","glob":"allow"})
    };
    if !full {
        value["external_directory"] = json!("deny");
    }
    if !network {
        value["webfetch"] = json!("deny");
        value["websearch"] = json!("deny");
    }
    value
}

fn effort(value: &ReasoningEffort) -> Result<&'static str, AppError> {
    match value {
        ReasoningEffort::Low => Ok("low"),
        ReasoningEffort::High => Ok("high"),
        ReasoningEffort::Xhigh | ReasoningEffort::Max => Ok("xhigh"),
        _ => Err(AppError::new(
            "reasoning_unsupported",
            "此工具不支持所选思考档位。",
        )),
    }
}

/// 工作区由外层进程限制写入路径。只读入口仍由 CLI 拒绝写入和命令执行。
fn copilot_permission_args(mode: &PermissionMode, sandboxed: bool) -> &'static [&'static str] {
    match mode {
        PermissionMode::Full => &["--allow-all"],
        PermissionMode::ReadOnly => &[
            "--allow-tool=read",
            "--deny-tool=write",
            "--deny-tool=shell",
        ],
        PermissionMode::Workspace if sandboxed => &[
            "--allow-tool=read",
            "--allow-tool=write",
            "--allow-tool=shell",
        ],
        PermissionMode::Workspace => &["--available-tools"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copilot_workspace_keeps_shell_inside_the_launcher() {
        for (mode, project) in [
            (PermissionMode::ReadOnly, true),
            (PermissionMode::ReadOnly, false),
            (PermissionMode::Workspace, true),
            (PermissionMode::Workspace, false),
        ] {
            let args = copilot_permission_args(&mode, project);
            assert!(!args.iter().any(|a| a.starts_with("--allow-all")));
            assert_eq!(
                args.contains(&"--allow-tool=shell"),
                project && mode == PermissionMode::Workspace
            );
        }
        let read_only = copilot_permission_args(&PermissionMode::ReadOnly, true);
        assert!(read_only.contains(&"--deny-tool=write"));
        assert!(!read_only.contains(&"--allow-tool=write"));
        let workspace = copilot_permission_args(&PermissionMode::Workspace, true);
        assert!(!workspace.iter().any(|a| a.starts_with("--available-tools")));
        assert!(workspace.contains(&"--allow-tool=write"));
        assert!(workspace.contains(&"--allow-tool=shell"));
        assert_eq!(
            copilot_permission_args(&PermissionMode::Full, true),
            ["--allow-all"]
        );
    }
}
