//! 桌面和外部 MCP 共用同一读写入口。目录准备不占用会话写锁。
use crate::commands::{ApplicationState, read_store, with_store};
use hanaloom_core::{AppError, ChatStart, ChatStarted, git_work::studio::*};
use hanaloom_integrations::chat_service::ChatService;
use tauri::{Emitter, Manager};

#[tauri::command]
pub async fn studio_read(
    app: tauri::AppHandle,
    session_id: String,
    query: StudioQuery,
) -> Result<StudioResult, AppError> {
    read(&app, session_id, query, false).await
}

pub(crate) async fn read(
    app: &tauri::AppHandle,
    session: String,
    query: StudioQuery,
    external: bool,
) -> Result<StudioResult, AppError> {
    let state = app.state::<ApplicationState>();
    let result = read_store(&state, move |s| {
        if external {
            s.require_external_access()?;
        }
        s.studio_read(&session, query)
    })
    .await?;
    if external {
        with_store(&state, |s| s.require_external_access()).await?;
    }
    Ok(result)
}

#[tauri::command]
pub async fn studio_write(
    app: tauri::AppHandle,
    session_id: String,
    expected_revision: u32,
    action: StudioAction,
) -> Result<StudioReceipt, AppError> {
    write(&app, session_id, expected_revision, action, None).await
}

pub(crate) async fn write(
    app: &tauri::AppHandle,
    session: String,
    revision: u32,
    action: StudioAction,
    epoch: Option<u64>,
) -> Result<StudioReceipt, AppError> {
    let state = app.state::<ApplicationState>();
    let owner = session.clone();
    if matches!(
        action,
        StudioAction::Remember { .. }
            | StudioAction::Acknowledge { .. }
            | StudioAction::Forget { .. }
    ) {
        let receipt = with_store(&state, move |s| {
            if epoch.is_some() {
                s.external_collaboration_epoch(epoch)?;
            }
            s.studio_decide(&owner, revision, action)
        })
        .await?;
        let _ = app.emit("state-committed", receipt.revision);
        let _ = app.emit("studio-changed", session);
        return Ok(receipt);
    }
    if let StudioAction::Revisit {
        id,
        text,
        request_id,
    } = action
    {
        let input = read_store(&state, move |s| {
            if epoch.is_some() {
                s.external_collaboration_epoch(epoch)?;
            }
            s.studio_revisit(&owner, revision, &id, text, request_id)
        })
        .await?;
        let run = launch(app, input, epoch).await?;
        let revision = run.snapshot.revision;
        let _ = app.emit("state-committed", revision);
        let _ = app.emit("studio-changed", &session);
        return Ok(StudioReceipt {
            revision,
            sessions: vec![session],
            failures: vec![],
        });
    }
    let restoring = matches!(action, StudioAction::Restore { .. });
    let prepared = read_store(&state, move |s| {
        if epoch.is_some() {
            s.external_collaboration_epoch(epoch)?;
        }
        s.studio_prepare(&owner, revision, action)
    })
    .await?;
    let committed = with_store(&state, move |s| {
        if epoch.is_some() {
            s.external_collaboration_epoch(epoch)?;
        }
        s.studio_commit(prepared)
    })
    .await;
    // 文件替换可能晚于安全节点提交失败。通知界面读取已提交版本，保留真实的失败信息。
    if restoring && committed.is_err() {
        if let Ok(rev) = read_store(&state, |s| Ok(s.dispatch_snapshot()?.revision)).await {
            let _ = app.emit("state-committed", rev);
        }
        let _ = app.emit("studio-changed", &session);
    }
    let StudioCommit {
        mut receipt,
        launches,
    } = committed?;
    let _ = app.emit("state-committed", receipt.revision);
    // 每个 start 只登记并启动一次运行，模型推理并行进行。启动失败保留副本供单独重试。
    for (child, text) in launches {
        let id = child.id.clone();
        let input = ChatStart {
            session: child,
            text,
            request_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: receipt.revision,
            image_ids: vec![],
            retry_of: None,
        };
        let started = launch(app, input, epoch).await;
        match started {
            Ok(run) => {
                receipt.revision = run.snapshot.revision;
                let _ = app.emit("state-committed", receipt.revision);
            }
            Err(error) => {
                receipt.failures.push(id.clone());
                with_store(&state, move |s| s.studio_start_failed(&id, &error)).await?;
            }
        }
    }
    let _ = app.emit("studio-changed", &session);
    let _ = app.emit("workspace-changed", session);
    Ok(receipt)
}

async fn launch(
    app: &tauri::AppHandle,
    input: ChatStart,
    epoch: Option<u64>,
) -> Result<ChatStarted, AppError> {
    let handle = app.clone();
    let service = app.state::<ChatService>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let changed = move |id: &str| {
            let _ = handle.emit("chat-changed", id);
        };
        match epoch {
            Some(epoch) => service.start_external(input, epoch, &[], changed),
            None => service.start_studio(input, changed),
        }
    })
    .await
    .map_err(|_| AppError::new("worker", "启动版本时发生错误。"))?
}
