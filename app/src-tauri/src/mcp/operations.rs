//! 所有外部调用均在桌面进程校验权限，复用用户界面的存储事务和变更通知。
use super::{
    NavigationProtection, agent_tools, bridge, connections, extensions, model_services,
    pipe::Request,
};
use crate::commands::{ApplicationState, apply_mutation, publish_mutation, with_store};
use base64::{Engine, engine::general_purpose::STANDARD};
use hanaloom_core::{AppError, Command, ExternalMcpAccess, Mutation, Store};
use hanaloom_integrations::chat_service::ChatService;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::Ordering};
use tauri::Manager;
use uuid::Uuid;

mod conversation;
mod state;
use conversation::{check_root, conversation, send};
use state::{Section, StateQuery, view};

fn invalid() -> AppError {
    AppError::new("invalid_arguments", "操作参数与当前工具定义不符。")
}
fn denied() -> AppError {
    AppError::new("mcp_access", "当前权限不允许此操作。")
}
fn parse<T: DeserializeOwned>(value: Value) -> Result<T, AppError> {
    serde_json::from_value(value).map_err(|_| invalid())
}
fn field<T: DeserializeOwned>(value: &Value, key: &str) -> Result<T, AppError> {
    parse(value[key].clone())
}
fn session_id(args: &Value) -> Result<String, AppError> {
    field(args, "sessionId")
}
fn check_session(s: &mut Store, id: &str) -> Result<(), AppError> {
    s.require_external_access()?;
    if !s
        .dispatch_snapshot()?
        .sessions
        .iter()
        .any(|session| session.id == id)
    {
        return Err(denied());
    }
    Ok(())
}

fn mutation(args: Value) -> Result<Mutation, AppError> {
    let command = args["command"].as_object().ok_or_else(invalid)?;
    let kind = command
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    let (_, required, optional) = bridge::COMMANDS
        .iter()
        .find(|(name, _, _)| *name == kind)
        .ok_or_else(denied)?;
    if let Some(field) = required.iter().find(|field| !command.contains_key(**field)) {
        return Err(AppError::new(
            "invalid_arguments",
            &format!("{kind} 缺少 {field}，请按工具定义补充。"),
        ));
    }
    if command.keys().any(|key| {
        key != "type" && !required.contains(&key.as_str()) && !optional.contains(&key.as_str())
    }) {
        return Err(AppError::new(
            "invalid_arguments",
            &format!("{kind} 包含无关字段，请核对该操作的参数。"),
        ));
    }
    parse(args)
}

fn protect_navigation(app: &tauri::AppHandle) -> Result<(), AppError> {
    let guard = app.state::<Arc<NavigationProtection>>();
    if guard.unsaved.load(Ordering::Acquire) || guard.chat.load(Ordering::Acquire) {
        return Err(AppError::new(
            "navigation_protected",
            "主窗口正在编辑，已保留当前位置。",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApprovalRequest {
    session_id: String,
    run_id: String,
    proposal: u32,
    expected_revision: u32,
}

pub(super) async fn respond(
    app: &tauri::AppHandle,
    request: Request,
    pid: Option<u32>,
) -> Result<Value, AppError> {
    let Request { name, args } = request;
    let state = app.state::<ApplicationState>();
    let (access, epoch) = with_store(&state, |s| {
        s.require_external_access()?;
        let access = s.external_mcp_access()?;
        Ok((
            access,
            (access == ExternalMcpAccess::Collaborate)
                .then(|| s.external_collaboration_epoch(None))
                .transpose()?,
        ))
    })
    .await?;
    if name == "capabilities" {
        return Ok(json!(access));
    }
    if !args.is_object()
        || !bridge::available(epoch.is_some())
            .iter()
            .any(|tool| tool.name == name)
    {
        return Err(denied());
    }
    match name.as_str() {
        "hanaloom_state" => {
            let query: StateQuery = parse(args)?;
            let window = query.view == Section::Window;
            #[cfg(target_arch = "x86_64")]
            let settings = matches!(query.view, Section::Settings | Section::All);
            let mut result = with_store(&state, move |s| view(s, query)).await?;
            #[cfg(target_arch = "x86_64")]
            if settings {
                result["voicePack"] = json!(app.state::<crate::voice::Voice>().snapshot());
            }
            if window {
                result["work"] = crate::lifecycle::window_work(app.clone(), app.state()).await?;
                result["visible"] = json!(
                    app.get_webview_window("main")
                        .is_some_and(|w| w.is_visible().unwrap_or(false))
                );
                result["unsaved"] = json!(super::has_uncommitted_input(app));
                result["composing"] = json!(
                    app.state::<Arc<NavigationProtection>>()
                        .chat
                        .load(Ordering::Acquire)
                );
                with_store(&state, |s| s.require_external_access()).await?;
            }
            Ok(result)
        }
        "hanaloom_show_window" => {
            let handle = app.clone();
            if args.get("action").is_some() || args.as_object().is_some_and(|o| o.is_empty()) {
                if args.as_object().is_none_or(|o| o.len() > 1) {
                    return Err(invalid());
                }
                let action = args
                    .get("action")
                    .map_or(Some("show"), Value::as_str)
                    .ok_or_else(invalid)?;
                // 窗口事件可能同步回调状态服务，不能在持有数据库锁时请求关闭。
                with_store(&state, move |s| s.external_collaboration_epoch(epoch)).await?;
                return match action {
                    "show" => Ok(json!({"visible":crate::lifecycle::show_main(app)?})),
                    "hide" => {
                        protect_navigation(app)?;
                        crate::lifecycle::hide_main(handle)?;
                        Ok(json!({"visible":false}))
                    }
                    "requestClose" => {
                        protect_navigation(app)?;
                        let window = app.get_webview_window("main").ok_or_else(invalid)?;
                        window.close().map_err(|_| {
                            AppError::new("window_unavailable", "无法请求关闭窗口。")
                        })?;
                        Ok(json!({"requested":true}))
                    }
                    _ => Err(invalid()),
                };
            }
            let request: ApprovalRequest = parse(args)?;
            let (snapshot, removed) = with_store(&state, move |s| {
                s.external_collaboration_epoch(epoch)?;
                protect_navigation(&handle)?;
                let source = hanaloom_core::TaskSource {
                    session_id: request.session_id,
                    run_id: request.run_id,
                };
                s.check_production_request(&source, request.proposal)?;
                apply_mutation(
                    &handle,
                    s,
                    Mutation {
                        expected_revision: request.expected_revision,
                        command: Command::OpenSession {
                            session_id: source.session_id,
                            origin: None,
                        },
                    },
                )
            })
            .await?;
            publish_mutation(app, snapshot.revision, removed);
            Ok(
                json!({"visible":crate::lifecycle::show_main(app)?,"revision":snapshot.revision,
                    "sessionId":snapshot.active_session_id,"awaitingUserConfirmation":true,"proposal":request.proposal}),
            )
        }
        "hanaloom_mutate" => {
            let input = mutation(args)?;
            let handle = app.clone();
            let (snapshot, removed) = with_store(&state, move |s| {
                s.external_collaboration_epoch(epoch)?;
                if matches!(
                    input.command,
                    Command::OpenSession { .. }
                        | Command::NewChat { .. }
                        | Command::Navigate { .. }
                        | Command::SetSettingsTab { .. }
                        | Command::SelectProject { .. }
                        | Command::SaveSession { .. }
                        | Command::SaveTask { .. }
                        | Command::SetSessionProject { .. }
                        | Command::DeleteProject { .. }
                        | Command::DeleteSession { .. }
                        | Command::SetProjectArchived { .. }
                        | Command::SetSessionArchived { .. }
                        | Command::AddProject { .. }
                        | Command::CreateProject { .. }
                ) {
                    protect_navigation(&handle)?;
                }
                apply_mutation(&handle, s, input)
            })
            .await?;
            publish_mutation(app, snapshot.revision, removed);
            Ok(
                json!({"revision":snapshot.revision,"activeSessionId":snapshot.active_session_id,"activeProjectId":snapshot.active_project_id,
                    "view":snapshot.view,"settingsTab":snapshot.settings_tab,"chatDraft":snapshot.chat_draft}),
            )
        }
        "hanaloom_send_message" => send(app, args, epoch.ok_or_else(denied)?).await,
        "hanaloom_start_task" => {
            let service = app.state::<ChatService>().inner().clone();
            let epoch = epoch.ok_or_else(denied)?;
            let started = crate::chat::start_saved_task(
                app,
                service,
                session_id(&args)?,
                field(&args, "expectedRevision")?,
                Some(epoch),
            )
            .await?;
            Ok(
                json!({"created":started.created,"run":started.run,"revision":started.snapshot.revision}),
            )
        }
        "hanaloom_agent_flow" => {
            let id: String = field(&args, "runId")?;
            let root = id.clone();
            with_store(&state, move |s| check_root(s, &root, None)).await?;
            let after = field(&args, "after")?;
            let before = field(&args, "before")?;
            let service = app.state::<ChatService>().inner().clone();
            let flow = tauri::async_runtime::spawn_blocking(move || {
                service.agent_flow(&id, after, before)
            })
            .await
            .map_err(|_| denied())??;
            with_store(&state, |s| s.require_external_access()).await?;
            Ok(json!(flow))
        }
        "hanaloom_stop_conversation" => {
            let session = session_id(&args)?;
            let run: String = field(&args, "runId")?;
            let group: Option<bool> = field(&args, "group")?;
            let service = app.state::<ChatService>().inner().clone();
            let epoch = epoch.ok_or_else(denied)?;
            Ok(json!(
                crate::chat::cancel_run(app, move || service.cancel_external(
                    &session,
                    &run,
                    epoch,
                    group.unwrap_or(false)
                ))
                .await?
            ))
        }
        "hanaloom_conversation" => {
            let input = parse(args)?;
            with_store(&state, move |s| conversation(s, input)).await
        }
        "hanaloom_control_history" => {
            let session = session_id(&args)?;
            let before = field::<Option<u32>>(&args, "before")?;
            with_store(&state, move |s| {
                check_session(s, &session)?;
                Ok(json!(s.control_history(&session, before)?))
            })
            .await
        }
        "hanaloom_conversation_search" => {
            let query = hanaloom_core::HistoryQuery {
                query: field(&args, "query")?,
                cursor: field(&args, "cursor")?,
            };
            let archived = field::<Option<bool>>(&args, "archived")?.unwrap_or_default();
            let sessions: Option<Vec<String>> = field(&args, "sessions")?;
            with_store(&state, move |s| {
                Ok(json!(s.external_history(
                    &query,
                    archived,
                    sessions.as_deref()
                )?))
            })
            .await
        }
        "hanaloom_conversation_export" => {
            let session = session_id(&args)?;
            let sections = field::<Option<Vec<hanaloom_core::DocumentSection>>>(&args, "sections")?;
            let cursor = field::<Option<hanaloom_core::DocumentCursor>>(&args, "cursor")?;
            with_store(&state, move |s| {
                s.external_document(&session, sections.as_deref(), cursor.as_ref())
            })
            .await
        }
        "hanaloom_run" | "hanaloom_conversation_image" => {
            let id: String = field(&args, "runId")?;
            let preview = (name == "hanaloom_run" && args["view"] == "preview")
                .then(|| app.state::<ChatService>().preview(&id))
                .flatten();
            with_store(&state, move |s| {
                let run = s.chat_run(&id)?.ok_or_else(denied)?;
                check_session(s, run.root_session())?;
                if name == "hanaloom_run" {
                    let view = field::<Option<String>>(&args, "view")?;
                    let after = field::<Option<u32>>(&args, "after")?;
                    return match (view.as_deref(), after) {
                        (None | Some("inspect"), None) => Ok(json!(s.member_inspection(
                            run.root_session(),
                            &run.member.id,
                            Some(&id)
                        )?)),
                        (Some("preview"), None) => Ok(json!({"status":run.status,"text":preview})),
                        (Some("activity"), after) => {
                            // 仅传动作、状态和时间。外部不返回终端原文及工具入参。
                            let steps = s.run_activity(&id, after.unwrap_or_default())?;
                            let next = steps
                                .last()
                                .map(|row| row.sequence)
                                .filter(|_| steps.len() == 64);
                            let items = steps
                                .iter()
                                .map(|row| {
                                    json!({"sequence":row.sequence,"at":row.at,
                                "step":{"phase":row.step.phase,"label":row.step.label}})
                                })
                                .collect::<Vec<_>>();
                            Ok(json!({"steps":items,"nextAfter":next}))
                        }
                        _ => Err(invalid()),
                    };
                }
                let image = s.chat_image_data(&id, &field::<String>(&args, "imageId")?)?;
                Ok(json!({"image":{"mimeType":image.mime,"data":STANDARD.encode(image.bytes)}}))
            })
            .await
        }
        "hanaloom_usage_overview" => {
            let session = field::<Option<String>>(&args, "sessionId")?;
            with_store(&state, move |s| {
                if let Some(id) = session {
                    check_session(s, &id)?;
                    return Ok(json!(s.session_usage(&id)?));
                }
                s.require_external_access()?;
                Ok(json!(s.usage_overview()?))
            })
            .await
        }
        "hanaloom_studio" => {
            let session = session_id(&args)?;
            if args.get("query").is_some()
                && args.get("action").is_none()
                && args.get("expectedRevision").is_none()
            {
                Ok(json!(
                    crate::studio::read(app, session, field(&args, "query")?, true).await?
                ))
            } else if args.get("query").is_none() {
                Ok(json!(
                    crate::studio::write(
                        app,
                        session,
                        field(&args, "expectedRevision")?,
                        field(&args, "action")?,
                        Some(epoch.ok_or_else(denied)?)
                    )
                    .await?
                ))
            } else {
                Err(invalid())
            }
        }
        "hanaloom_workspace" => {
            let session = session_id(&args)?;
            let root = field::<Option<String>>(&args, "root")?;
            let query = field(&args, "query")?;
            let read = with_store(&state, move |s| {
                check_session(s, &session)?;
                s.workspace_read(&session, root.as_deref(), query)
            })
            .await?;
            let output = crate::workspace::execute(app, read).await?;
            with_store(&state, |s| s.require_external_access()).await?;
            Ok(json!(output))
        }
        "hanaloom_workspace_action" => {
            if args["action"]["kind"] == "openProjectFolder" {
                let project: String = field(&args, "projectId")?;
                let folder = with_store(&state, move |s| {
                    s.external_collaboration_epoch(epoch)?;
                    s.project_folder(&project)
                })
                .await?;
                crate::commands::reveal_project(folder).await?;
                return Ok(json!({"completed":true}));
            }
            let session = session_id(&args)?;
            let id = session.clone();
            let project: String = field(&args, "projectId")?;
            let action = field(&args, "action")?;
            let location = with_store(&state, move |s| {
                s.external_collaboration_epoch(epoch)?;
                check_session(s, &id)?;
                s.workspace_action(&id, &project, action)
            })
            .await?;
            crate::workspace::finish_action(app, session, location).await?;
            Ok(json!({"completed":true}))
        }
        "hanaloom_web_page" => Ok(json!(
            crate::research::read_page(
                &state,
                field(&args, "runId")?,
                field(&args, "sourceId")?,
                true
            )
            .await?
        )),
        "hanaloom_browser" | "hanaloom_desktop_control" => {
            control(app, name == "hanaloom_browser", args, pid, epoch).await
        }
        "hanaloom_agent_tools" => agent_tools::operate(app, parse(args)?).await,
        "hanaloom_native_models" => connections::native_models(app, parse(args)?).await,
        "hanaloom_accounts" => connections::account(app, parse(args)?).await,
        "hanaloom_extensions" => extensions::operate(app, parse(args)?).await,
        "hanaloom_model_service" => model_services::operate(app, parse(args)?).await,
        "hanaloom_credentials_bind" => model_services::bind(app, parse(args)?).await,
        "hanaloom_search_settings" => {
            crate::research::external_search(app, &state, parse(args)?).await
        }
        "hanaloom_guide" => crate::guide::external_guide(app, field(&args, "action")?).await,
        "hanaloom_preset_catalog" => crate::preset_catalog::operate(app, parse(args)?).await,
        "hanaloom_app_update" => Ok(json!(
            crate::app_update::operate(app, parse(args)?, true).await?
        )),
        "hanaloom_run_cache" => Ok(json!(
            crate::maintenance::operate(app, field(&args, "action")?, true).await?
        )),
        "hanaloom_diagnostics" => Ok(json!(
            crate::maintenance::diagnostics_report(app, true).await?
        )),
        _ => Err(invalid()),
    }
}

async fn control(
    app: &tauri::AppHandle,
    browser: bool,
    args: Value,
    pid: Option<u32>,
    epoch: Option<u64>,
) -> Result<Value, AppError> {
    let session = session_id(&args)?;
    let operation: String = field(&args, "operation")?;
    let state = app.state::<ApplicationState>();
    let id = session.clone();
    with_store(&state, move |s| check_session(s, &id)).await?;
    let page = app.state::<crate::browser::BrowserControl>();
    let desktop = app.state::<crate::desktop::DesktopControl>();
    if operation == "state" {
        let result = if browser {
            json!(page.snapshot(session).await?)
        } else {
            json!(desktop.state(&session)?)
        };
        with_store(&state, |s| s.require_external_access()).await?;
        return Ok(result);
    }
    let epoch = epoch.ok_or_else(denied)?;
    let revision: Uuid = field(&args, "revision")?;
    match operation.as_str() {
        "act" => {
            let access = (epoch, pid.ok_or_else(denied)?);
            let request = field(&args, "requestId")?;
            if browser {
                return page
                    .external_action(session, revision, request, field(&args, "action")?, access)
                    .await;
            }
            let mut reply = desktop
                .external_action(session, revision, request, field(&args, "action")?, access)
                .await?;
            if let Some(image) = reply.image {
                reply.data["image"] =
                    json!({"mimeType":image.mime,"data":STANDARD.encode(image.bytes)});
            }
            Ok(reply.data)
        }
        "revoke" => {
            let stop = field(&args, "stop")?;
            if browser {
                return Ok(json!(
                    page.external_revoke(session, revision, stop, epoch).await?
                ));
            }
            let desktop = desktop.inner().clone();
            with_store(&state, move |s| {
                s.external_collaboration_epoch(Some(epoch))?;
                Ok(json!(desktop.revoke(
                    &session,
                    &revision.to_string(),
                    stop
                )?))
            })
            .await
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_tools_use_unique_hanaloom_names_in_both_access_modes() {
        for write in [false, true] {
            let tools = bridge::available(write);
            let mut names = std::collections::HashSet::new();
            for tool in tools {
                assert!(tool.name.starts_with("hanaloom_"), "{}", tool.name);
                assert!(names.insert(tool.name.as_ref()), "{}", tool.name);
            }
            assert!(names.contains("hanaloom_state"));
            assert_eq!(names.contains("hanaloom_start_task"), write);
        }
    }

    #[test]
    fn appearance_commands_accept_only_supported_settings() {
        let parse = |command: Value| mutation(json!({"command":command,"expectedRevision":0}));
        for language in ["system", "zh-CN", "en"] {
            let command = json!({"type":"setLanguage", "language":language});
            let parsed = parse(command.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed.command).unwrap(), command);
        }
        for theme in ["system", "light", "dark"] {
            let command = json!({"type":"setTheme", "theme":theme});
            let parsed = parse(command.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed.command).unwrap(), command);
        }
        for command in [
            json!({"type":"setLanguage"}),
            json!({"type":"setLanguage","language":"fr"}),
            json!({"type":"setLanguage","language":"en","theme":"dark"}),
            json!({"type":"setTheme","theme":"en"}),
        ] {
            assert_eq!(parse(command).unwrap_err().code, "invalid_arguments");
        }
    }

    #[test]
    fn discovery_and_execution_share_the_same_commands() {
        let tools = bridge::available(true);
        let tool = tools.iter().find(|t| t.name == "hanaloom_mutate").unwrap();
        let schema = serde_json::to_value(tool).unwrap();
        let choices = schema["inputSchema"]["properties"]["command"]["oneOf"]
            .as_array()
            .unwrap();
        assert_eq!(choices.len(), bridge::COMMANDS.len());
        for choice in choices {
            let fields = choice["properties"].as_object().unwrap();
            assert!(fields.values().all(Value::is_object));
            if fields["type"]["const"] == "setSessionProject" {
                assert_eq!(fields["projectId"]["minLength"].as_u64().unwrap_or(0), 0);
            }
            for item in choice["required"].as_array().unwrap() {
                assert!(fields.contains_key(item.as_str().unwrap()));
            }
        }
        for name in [
            "confirmProduction",
            "setExternalMcpAccess",
            "activateTool",
            "saveProvider",
        ] {
            assert_eq!(
                mutation(json!({"command":{"type":name},"expectedRevision":0}))
                    .unwrap_err()
                    .code,
                "mcp_access"
            );
        }
        for command in [
            json!({"type":"saveTask"}),
            json!({"type":"newChat","sessionId":"unused"}),
        ] {
            assert_eq!(
                mutation(json!({"command":command,"expectedRevision":0}))
                    .unwrap_err()
                    .code,
                "invalid_arguments"
            );
        }
        assert!(matches!(
            mutation(json!({"command":{"type":"newChat"},"expectedRevision":0}))
                .unwrap()
                .command,
            Command::NewChat { project_id: None }
        ));
    }

    #[test]
    fn read_only_discovery_excludes_writes_and_summary_excludes_large_objects() {
        let read = bridge::available(false);
        for write in [false, true] {
            let studio = bridge::available(write)
                .iter()
                .find(|t| t.name == "hanaloom_studio")
                .unwrap();
            let properties = studio.input_schema["properties"].as_object().unwrap();
            assert!(properties.contains_key("query"));
            assert!(properties.contains_key("sessionId"));
            assert_eq!(properties.contains_key("action"), write);
            assert_eq!(properties.contains_key("expectedRevision"), write);
            assert_eq!(properties.len(), if write { 4 } else { 2 });
        }
        for name in [
            "hanaloom_mutate",
            "hanaloom_send_message",
            "hanaloom_start_task",
            "hanaloom_show_window",
            "hanaloom_credentials_bind",
            "hanaloom_stop_conversation",
        ] {
            assert!(!read.iter().any(|t| t.name == name));
        }
        let schema = serde_json::to_string(read).unwrap();
        for field in [
            "clearKey",
            "setAutomatic",
            "requestInstall",
            "clickAt",
            "setText",
        ] {
            assert!(!schema.contains(&format!("\"{field}\"")));
        }
        for name in [
            "connectStdio",
            "importDiscovered",
            "setEnabled",
            "requestInstall",
            "activate",
            "login",
        ] {
            assert!(!schema.contains(&format!("\"const\":\"{name}\"")));
        }
        let mut s = Store::open(std::path::Path::new(":memory:")).unwrap();
        s.set_external_mcp_access(ExternalMcpAccess::ReadOnly)
            .unwrap();
        let summary = view(&mut s, parse(json!({"view":"summary"})).unwrap()).unwrap();
        assert_eq!(summary["access"], "readOnly");
        assert!(summary.get("teams").is_none() && summary.get("tasks").is_none());
        let active = view(&mut s, parse(json!({"view":"running"})).unwrap()).unwrap();
        assert_eq!(active["running"], json!([]));
        assert!(
            view(
                &mut s,
                parse(json!({"view":"teams","sessionId":"x"})).unwrap()
            )
            .is_err()
        );
        s.set_external_mcp_access(ExternalMcpAccess::Off).unwrap();
        assert!(view(&mut s, parse(json!({})).unwrap()).is_err());
        assert!(s.external_running().is_err());
    }
}
