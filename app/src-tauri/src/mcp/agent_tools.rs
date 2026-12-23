use super::bridge::tool;
use crate::{
    commands::{ApplicationState, with_store},
    integrations::publish,
    tools::{self, ToolState},
};
use hanaloom_core::{AppError, Command, Mutation, Snapshot, ToolOperation, ToolOperationKind};
use hanaloom_integrations::chat;
use rmcp::model::Tool;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::Manager;
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum AgentToolsAction {
    List,
    SetEnabled {
        expected_revision: u32,
        runtime_id: String,
        enabled: bool,
    },
    CheckUpdates {
        #[serde(default)]
        force: bool,
    },
    Install {
        expected_revision: u32,
        runtime_id: String,
        request_id: Uuid,
    },
    Uninstall {
        expected_revision: u32,
        runtime_id: String,
        request_id: Uuid,
    },
    Operation {
        operation_id: Uuid,
    },
    Cancel {
        operation_id: Uuid,
    },
}

pub(super) fn definition(write: bool) -> Tool {
    let mut actions = vec![
        json!({
            "type":"object","properties":{"action":{"const":"list"}},
            "required":["action"],"additionalProperties":false
        }),
        operation_action("operation"),
    ];
    if write {
        actions.push(json!({
            "type":"object",
            "properties":{
                "action":{"const":"setEnabled"},"runtimeId":{"type":"string","minLength":1},
                "expectedRevision":{"type":"integer","minimum":0,"maximum":u32::MAX},
                "enabled":{"type":"boolean"}
            },
            "required":["action","runtimeId","expectedRevision","enabled"],
            "additionalProperties":false
        }));
        actions.push(json!({
            "type":"object","properties":{"action":{"const":"checkUpdates"},"force":{"type":"boolean"}},
            "required":["action"],"additionalProperties":false
        }));
        for action in ["install", "uninstall"] {
            actions.push(json!({
                "type":"object",
                "properties":{
                    "action":{"const":action},"runtimeId":{"type":"string","minLength":1},
                    "expectedRevision":{"type":"integer","minimum":0,"maximum":u32::MAX},
                    "requestId":{"type":"string","format":"uuid"}
                },
                "required":["action","runtimeId","expectedRevision","requestId"],
                "additionalProperties":false
            }));
        }
        actions.push(operation_action("cancel"));
    }
    tool(
        "hanaloom_agent_tools",
        if write {
            "list 查看已接入 Agent 和修订。checkUpdates 启动版本检查，install 安装或更新，uninstall 移除受管版本，setEnabled 管理启停。安装和卸载返回 operation.id，使用 operation 查询或 cancel 请求取消安装。"
        } else {
            "list 读取已接入 Agent、版本和启停状态，operation 读取安装或卸载进度。"
        },
        json!({"type":"object","oneOf":actions}),
    )
}

fn operation_action(action: &str) -> Value {
    json!({
        "type":"object",
        "properties":{"action":{"const":action},"operationId":{"type":"string","format":"uuid"}},
        "required":["action","operationId"],"additionalProperties":false
    })
}

fn find_operation(snapshot: &Snapshot, id: Uuid) -> Result<&ToolOperation, AppError> {
    let id = id.to_string();
    snapshot
        .tool_operations
        .iter()
        .find(|operation| operation.id == id)
        .ok_or_else(|| AppError::new("tool_operation_missing", "没有找到此工具操作。"))
}

pub(super) async fn operate(
    app: &tauri::AppHandle,
    input: AgentToolsAction,
) -> Result<Value, AppError> {
    let state = app.state::<ApplicationState>();
    match input {
        AgentToolsAction::List => {
            let tools = app.state::<ToolState>().inner().clone();
            with_store(&state, |store| store.require_external_access()).await?;
            let (snapshot, catalog) = tools::detect_tools(app).await?;
            let runtimes: Vec<_> = catalog.into_iter()
                    .map(|tool| {
                        let update = snapshot.tool_updates.iter().find(|update| {
                            update.runtime_id == tool.id
                                && tool.installed
                                && update.installed_version == tool.installed_version
                        });
                        let operation = snapshot.tool_operations.iter().rev()
                            .find(|operation| operation.runtime_id == tool.id);
                        json!({
                            "runtimeId": tool.id, "name": tool.name, "installed": tool.installed,
                            "installedVersion": tool.installed_version, "installable": tool.installable,
                            "managed": tool.managed, "enabled": !snapshot.disabled_runtimes.contains(&tool.id),
                            "runnable": tool.runnable, "usingSystem": tool.using_system,
                            "needsNode": tool.needs_node,
                            "updateStatus": update.map(|entry| &entry.status),
                            "updateMessage": update.map(|entry| &entry.message),
                            "latestVersion": update.and_then(|entry| entry.latest_version.as_ref()),
                            "checkedAt": update.map(|entry| entry.checked_at),
                            "pendingPhase": operation.filter(|entry| !entry.finished).map(|entry| &entry.phase),
                            "operation": operation,
                            "projectPermissions": tool.project_permissions, "imageInput": tool.chat_images,
                            "reasoningEfforts": tool.reasoning_efforts,
                        })
                    })
                    .collect();
            with_store(&state, |store| store.require_external_access()).await?;
            Ok(
                json!({"revision":snapshot.revision,"runtimes":runtimes,"checkingUpdates":tools.checking_updates()}),
            )
        }
        AgentToolsAction::SetEnabled {
            expected_revision,
            runtime_id,
            enabled,
        } => {
            let app = app.clone();
            with_store(&state, move |store| {
                store.require_external_collaboration()?;
                if !chat::supports(&runtime_id) {
                    return Err(AppError::new(
                        "invalid_runtime",
                        "请从工具目录选择已接入的 Agent。",
                    ));
                }
                let next = store.apply(Mutation {
                    expected_revision,
                    command: Command::SetToolEnabled {
                        runtime_id: runtime_id.clone(),
                        enabled,
                    },
                })?;
                let revision = publish(&app, next).revision;
                Ok(json!({"runtimeId":runtime_id,"enabled":enabled,"revision":revision}))
            })
            .await
        }
        AgentToolsAction::CheckUpdates { force } => {
            let worker = tools::start_update_check(app, force, true).await?;
            Ok(json!({
                "started": worker.is_some(),
                "checkingUpdates": app.state::<ToolState>().checking_updates(),
            }))
        }
        AgentToolsAction::Install {
            expected_revision,
            runtime_id,
            request_id,
        } => {
            start(
                app,
                expected_revision,
                runtime_id,
                request_id,
                ToolOperationKind::Install,
            )
            .await
        }
        AgentToolsAction::Uninstall {
            expected_revision,
            runtime_id,
            request_id,
        } => {
            start(
                app,
                expected_revision,
                runtime_id,
                request_id,
                ToolOperationKind::Uninstall,
            )
            .await
        }
        AgentToolsAction::Operation { operation_id } => {
            with_store(&state, move |store| {
                store.require_external_access()?;
                let snapshot = store.snapshot()?;
                let operation = find_operation(&snapshot, operation_id)?;
                Ok(json!({"revision": snapshot.revision, "operation": operation}))
            })
            .await
        }
        AgentToolsAction::Cancel { operation_id } => {
            let tools = app.state::<ToolState>().inner().clone();
            with_store(&state, move |store| {
                store.require_external_collaboration()?;
                let snapshot = store.snapshot()?;
                let operation = find_operation(&snapshot, operation_id)?;
                let requested = !operation.finished
                    && tools.cancel_install(&operation.runtime_id, Some(&operation.id))?;
                Ok(json!({"revision": snapshot.revision, "operation": operation, "requested": requested}))
            }).await
        }
    }
}

async fn start(
    app: &tauri::AppHandle,
    expected_revision: u32,
    runtime_id: String,
    request_id: Uuid,
    kind: ToolOperationKind,
) -> Result<Value, AppError> {
    let (snapshot, operation) = tools::start_tool_operation(
        app,
        expected_revision,
        runtime_id,
        kind,
        false,
        Some(request_id),
    )
    .await?;
    Ok(json!({"revision": snapshot.revision, "operation": operation}))
}
