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

/// 只放行本轮目录中的沟通工具。一般邀请、停止、项目写入和第三方 MCP 不随讨论权限开放。
fn communication(name: &str) -> bool {
    matches!(
        name,
        "team_chat"
            | "team_plan"
            | "agent_list"
            | "agent_send"
            | "agent_read"
            | "agent_wait"
            | "agent_wake"
    )
}

/// Cline 的无终端计划模式会拒绝每个需确认的 MCP 调用。先在独立配置中关掉
/// 命令、联网、编辑和自带的派生任务，再给本轮保留下来的工具配置非交互调用。
pub(super) fn cline_read_only(
    profile: &Path,
    command: &mut std::process::Command,
) -> Result<(), AppError> {
    let path = profile.join("data/settings/global-settings.json");
    write_json(
        &path,
        json!({
            "tools":{"web_search":{"enabled":false}},
            "disabledTools":[
                "run_commands","fetch_web_content","ask_question","spawn_agent","ux_verifier",
                "write_to_file","edit_file","write_files","edit_files","apply_patch",
                "team_spawn_teammate","team_shutdown_teammate","team_status","team_task","team_run_task",
                "team_cancel_run","team_list_runs","team_await_runs","team_send_message","team_broadcast",
                "team_read_mailbox","team_mission_log","team_cleanup","team_create_outcome",
                "team_attach_outcome_fragment","team_review_outcome_fragment","team_finalize_outcome","team_list_outcomes"
            ]
        }),
    )?;
    command.env("CLINE_GLOBAL_SETTINGS_PATH", path);
    Ok(())
}

/// Gemini 的 trust 不覆盖计划模式。临时策略只对当前服务、当前模式及列出的工具生效。
fn gemini_policy(profile: &Path, names: &[&str]) -> Result<(), AppError> {
    let dir = profile.join(".gemini/policies");
    std::fs::create_dir_all(&dir).map_err(|_| invalid())?;
    let policy = format!(
        "[[rule]]\nmcpName = \"hanaloom\"\ntoolName = {}\ndecision = \"allow\"\npriority = 100\nmodes = [\"plan\"]\n",
        json!(names)
    );
    std::fs::write(dir.join("hanaloom.toml"), policy).map_err(|_| invalid())
}

impl PreparedChat {
    pub(crate) fn mount_tools(
        &mut self,
        url: &str,
        token: &str,
        catalog: &mut Vec<Value>,
        read_only: bool,
        host_continuation: bool,
    ) -> Result<(), AppError> {
        self.tools_token = zeroize::Zeroizing::new(token.to_owned());
        let profile = self._profile.path();
        let team = catalog.iter().any(|t| t["name"] == "team_chat");
        // 这两种 CLI 没有按 MCP 工具逐项同意的非交互入口。只在 Windows 只读宿主内
        // 开启，并实际收窄服务端目录，避免把同一服务的其它操作带入授权范围。
        #[cfg(windows)]
        let limited = self._profile.restricted()
            && team
            && read_only
            && matches!(self.format, Format::Cline | Format::ZCode);
        #[cfg(not(windows))]
        let limited = false;
        // 续聊只发给主持人。允许他用原名单发出邀请，不开放临时建人或改权限。
        let restricted_team =
            team && read_only && matches!(self.format, Format::Claude | Format::Gemini);
        let roster_only = host_continuation && (limited || restricted_team);
        if roster_only && let Some(invite) = catalog.iter_mut().find(|t| t["name"] == "agent_start")
        {
            let schema = &mut invite["inputSchema"];
            let properties = schema["properties"].as_object_mut().ok_or_else(invalid)?;
            properties.retain(|key, _| matches!(key.as_str(), "memberId" | "message"));
            schema["required"] = json!(["memberId", "message"]);
            schema["additionalProperties"] = json!(false);
        }
        let allowed = |name: &str| communication(name) || (roster_only && name == "agent_start");
        if limited {
            catalog.retain(|t| t["name"].as_str().is_some_and(allowed));
        }
        let discussion: Vec<_> = if restricted_team {
            catalog
                .iter()
                .filter_map(|tool| tool["name"].as_str())
                .filter(|name| allowed(name))
                .collect()
        } else {
            Vec::new()
        };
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
                } else if team {
                    // 兼容模型需要首个请求就带有完整工具定义，不能只收到 ToolSearch 占位符。
                    self.command.env("ENABLE_TOOL_SEARCH", "false");
                }
                let config = json!({"mcpServers":{"hanaloom":http}});
                self.command.arg("--mcp-config").arg(config.to_string());
                if discussion.is_empty() {
                    self.command.args(["--allowedTools", "mcp__hanaloom"]);
                } else {
                    super::claude::allow_discussion(&mut self.command, &discussion);
                }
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
                if !discussion.is_empty() {
                    gemini_policy(profile, &discussion)?;
                }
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
                if limited {
                    self.read_only_option = Some(("--auto-approve", "true"));
                }
                write_json(
                    &profile.join("data/settings/cline_mcp_settings.json"),
                    json!({"mcpServers":{"hanaloom":{
                        "transport":{"type":"streamableHttp","url":url,"headers":headers}
                    }}}),
                )?;
            }
            Format::ZCode => {
                let mut config = json!({"mcp":{"servers":{"hanaloom":http}}});
                if limited {
                    config["plugins"] = json!({"enabled":false});
                    self.read_only_option = Some(("--mode", "guarded"));
                    self.command.args(["--disallowed-tools", concat!(
                        "WebFetch,WebSearch,Bash,Edit,Write,Agent,AskUserQuestion,EnterPlanMode,ExitPlanMode,",
                        "SendMessage,Skill,TaskStop,TodoWrite,ListSessions,ReadSession,CreateSession,",
                        "ForkSession,SendToSession,WaitSessions,InterruptSession,RenameSession,ListModels,mcp__node_repl__js"
                    )]);
                }
                write_json(&profile.join(".zcode/cli/config.json"), config)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_cache::RunProfile;
    use hanaloom_core::{PermissionMode, ToolInstallation, UsageModel};
    use std::process::Command;

    fn mounted(format: Format, read_only: bool, catalog: &[Value]) -> PreparedChat {
        mount_fixture(format, read_only, &mut catalog.to_vec(), false)
    }

    fn mount_fixture(
        format: Format,
        read_only: bool,
        catalog: &mut Vec<Value>,
        restricted: bool,
    ) -> PreparedChat {
        mount_as(format, read_only, catalog, restricted, false)
    }

    fn mount_as(
        format: Format,
        read_only: bool,
        catalog: &mut Vec<Value>,
        restricted: bool,
        host_continuation: bool,
    ) -> PreparedChat {
        let profile = RunProfile::new(&std::env::temp_dir(), "agent-").unwrap();
        #[cfg(windows)]
        let profile = {
            let mut profile = profile;
            if restricted {
                profile.restrict().unwrap();
            }
            profile
        };
        #[cfg(not(windows))]
        assert!(!restricted);
        let mut command = Command::new("fixture");
        if format == Format::Cline && read_only {
            cline_read_only(profile.path(), &mut command).unwrap();
        } else if format == Format::Gemini {
            write_json(
                &profile.path().join(".gemini/settings.json"),
                json!({"model":{"name":"fixture"}}),
            )
            .unwrap();
        } else if format == Format::Claude {
            let mode = if read_only {
                PermissionMode::ReadOnly
            } else {
                PermissionMode::Workspace
            };
            super::super::claude::configure(&mut command, &mode, false);
        }
        let mut prepared = PreparedChat::new(
            &ToolInstallation {
                runtime_id: "fixture".into(),
                version: "1".into(),
                root: String::new(),
                entry: "fixture".into(),
                node_based: false,
            },
            command,
            profile,
            Default::default(),
            String::new(),
            format,
            UsageModel {
                provider_id: "test".into(),
                provider_name: "test".into(),
                model_id: "test".into(),
                preset: None,
                cli_context_window: None,
            },
        );
        prepared
            .mount_tools(
                "http://127.0.0.1:1/mcp",
                "fixture",
                catalog,
                read_only,
                host_continuation,
            )
            .unwrap();
        prepared
    }

    #[test]
    fn read_only_host_can_reinvite_the_roster_without_creating_new_members() {
        for format in [Format::Claude, Format::Gemini, Format::Cline, Format::ZCode] {
            if !cfg!(windows) && matches!(format, Format::Cline | Format::ZCode) {
                continue;
            }
            let mut tools = vec![
                json!({"name":"team_chat"}),
                json!({"name":"agent_start","inputSchema":{"properties":{
                    "memberId":{"type":"string"},"message":{"type":"string"},
                    "runtime":{},"permission":{},"name":{},"prompt":{}
                }}}),
                json!({"name":"agent_stop"}),
            ];
            let p = mount_as(format, true, &mut tools, cfg!(windows), true);
            let schema = &tools[1]["inputSchema"];
            assert_eq!(schema["required"], json!(["memberId", "message"]));
            assert_eq!(schema["additionalProperties"], false);
            assert_eq!(schema["properties"].as_object().unwrap().len(), 2);
            assert_eq!(schema["properties"]["memberId"]["type"], "string");
            assert_eq!(schema["properties"]["message"]["type"], "string");
            match format {
                Format::Claude => assert!(
                    p.command
                        .get_args()
                        .any(|a| a == "mcp__hanaloom__team_chat,mcp__hanaloom__agent_start")
                ),
                Format::Gemini => {
                    let policy = std::fs::read_to_string(
                        p._profile.path().join(".gemini/policies/hanaloom.toml"),
                    )
                    .unwrap();
                    let rules: Value = toml::from_str(&policy).unwrap();
                    assert_eq!(
                        rules["rule"][0]["toolName"],
                        json!(["team_chat", "agent_start"])
                    );
                }
                _ => assert_eq!(tools.len(), 2),
            }
        }
    }

    #[test]
    fn read_only_team_options_require_an_isolated_host_and_team_tools() {
        let team = json!({"name":"team_chat"});
        let tool = json!({"name":"mcp_1"});
        for format in [Format::Cline, Format::ZCode] {
            for (read_only, restricted, tools) in [
                (true, false, vec![team.clone(), tool.clone()]),
                (true, cfg!(windows), vec![tool.clone()]),
                (false, cfg!(windows), vec![team.clone(), tool.clone()]),
            ] {
                let mut catalog = tools.clone();
                let prepared = mount_fixture(format, read_only, &mut catalog, restricted);
                assert_eq!(catalog, tools);
                assert!(prepared.read_only_option.is_none());
                assert!(
                    !prepared
                        .command
                        .get_args()
                        .any(|arg| arg == "--disallowed-tools")
                );
                assert!(
                    prepared
                        ._profile
                        .path()
                        .join("data/settings/global-settings.json")
                        .exists()
                        == (format == Format::Cline && read_only)
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn cline_and_zcode_read_only_teams_keep_only_current_communication_tools() {
        for format in [Format::Cline, Format::ZCode] {
            for allowed in [
                &["team_chat"][..],
                &["team_chat", "agent_send", "team_plan"][..],
            ] {
                let mut catalog: Vec<_> = allowed
                    .iter()
                    .copied()
                    .chain([
                        "agent_start",
                        "agent_stop",
                        "mcp_1",
                        "project_git",
                        "project_preview",
                    ])
                    .map(|name| json!({"name":name}))
                    .collect();
                let prepared = mount_fixture(format, true, &mut catalog, true);
                assert_eq!(
                    catalog,
                    allowed
                        .iter()
                        .map(|name| json!({"name":name}))
                        .collect::<Vec<_>>()
                );
                let config = |file| -> Value {
                    serde_json::from_slice(
                        &std::fs::read(prepared._profile.path().join(file)).unwrap(),
                    )
                    .unwrap()
                };
                if format == Format::Cline {
                    assert_eq!(prepared.read_only_option, Some(("--auto-approve", "true")));
                    let settings = config("data/settings/global-settings.json");
                    assert_eq!(settings["tools"]["web_search"]["enabled"], false);
                    let disabled = settings["disabledTools"].as_array().unwrap();
                    for name in [
                        "run_commands",
                        "fetch_web_content",
                        "edit_file",
                        "write_to_file",
                        "apply_patch",
                        "spawn_agent",
                        "team_spawn_teammate",
                    ] {
                        assert!(disabled.contains(&json!(name)));
                    }
                } else {
                    assert_eq!(prepared.read_only_option, Some(("--mode", "guarded")));
                    assert_eq!(
                        config(".zcode/cli/config.json")["plugins"]["enabled"],
                        false
                    );
                    let mut args = prepared.command.get_args();
                    assert!(args.any(|arg| arg == "--disallowed-tools"));
                    let disabled: Vec<_> =
                        args.next().unwrap().to_str().unwrap().split(',').collect();
                    for name in [
                        "WebFetch",
                        "WebSearch",
                        "Bash",
                        "Write",
                        "Edit",
                        "Agent",
                        "CreateSession",
                    ] {
                        assert!(disabled.contains(&name));
                    }
                }
            }
        }
    }

    #[test]
    fn gemini_plan_only_allows_the_current_communication_catalog() {
        let tools = [
            "team_chat",
            "team_plan",
            "agent_read",
            "agent_send",
            "agent_list",
            "agent_wait",
            "agent_wake",
            "agent_start",
            "agent_stop",
            "mcp_1",
            "project_git",
        ];
        let catalog: Vec<_> = tools.iter().map(|name| json!({"name":name})).collect();
        for (available, allowed) in [(&catalog[..], &tools[..7]), (&catalog[..1], &tools[..1])] {
            let prepared = mounted(Format::Gemini, true, available);
            let dir = prepared._profile.path().join(".gemini");
            let policy = std::fs::read_to_string(dir.join("policies/hanaloom.toml")).unwrap();
            let rules: Value = toml::from_str(&policy).unwrap();
            assert_eq!(
                rules["rule"],
                json!([{
                    "mcpName":"hanaloom","toolName":allowed,"modes":["plan"],"decision":"allow","priority":100
                }])
            );
            let settings: Value =
                serde_json::from_slice(&std::fs::read(dir.join("settings.json")).unwrap()).unwrap();
            assert_eq!(settings["model"]["name"], "fixture");
            assert_eq!(
                settings["mcpServers"]["hanaloom"]["httpUrl"],
                "http://127.0.0.1:1/mcp"
            );
        }
        for (readonly, available) in [(true, &catalog[2..]), (false, &catalog[..])] {
            let prepared = mounted(Format::Gemini, readonly, available);
            assert!(!prepared._profile.path().join(".gemini/policies").exists());
        }
    }

    #[test]
    fn claude_discussion_loads_tools_without_editing_or_blanket_approval() {
        let catalog = [
            json!({"name":"team_chat"}),
            json!({"name":"team_plan"}),
            json!({"name":"task_create"}),
        ];
        let prepared = mounted(Format::Claude, true, &catalog);
        let args: Vec<_> = prepared
            .command
            .get_args()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert!(args.windows(2).any(|w| w == ["--tools", "Read,Glob,Grep"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--permission-mode", "dontAsk"])
        );
        assert!(args.windows(2).any(|w| w
            == [
                "--allowedTools",
                "mcp__hanaloom__team_chat,mcp__hanaloom__team_plan"
            ]));
        assert!(
            !args.contains(&"mcp__hanaloom") && !args.contains(&"--dangerously-skip-permissions")
        );
        assert!(
            prepared
                .command
                .get_envs()
                .any(|(k, v)| k == "ENABLE_TOOL_SEARCH" && v == Some("false".as_ref()))
        );
        let solo = mounted(Format::Claude, true, &catalog[2..]);
        assert!(
            solo.command
                .get_args()
                .any(|s| s.to_string_lossy().contains("\"defaultMode\":\"plan\""))
        );
        assert!(!solo.command.get_args().any(|s| s == "dontAsk"));
        let writing = mounted(Format::Claude, false, &catalog);
        assert!(writing.command.get_args().any(|s| s == "acceptEdits"));
        assert!(!writing.command.get_args().any(|s| s == "--tools"));
    }
}
