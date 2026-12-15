//! 发送、讨论补充与历史读取共享桌面会话服务，成员和根运行不能跨会话互换。
use super::{check_session, denied, invalid, parse};
use crate::commands::{ApplicationState, with_store};
use base64::{Engine, engine::general_purpose::STANDARD};
use hanaloom_core::{AppError, ChatStart, IncomingImage, QueueAction, QueueEdit, Store};
use hanaloom_integrations::chat_service::ChatService;
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{Emitter, Manager};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    name: String,
    data: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Send {
    session_id: String,
    request_id: Uuid,
    expected_revision: u32,
    #[serde(default)]
    text: String,
    #[serde(default)]
    images: Vec<Image>,
    retry_of: Option<String>,
    feedback_run_id: Option<String>,
    queue_action: Option<QueueAction>,
}

pub(super) async fn send(
    app: &tauri::AppHandle,
    args: Value,
    epoch: u64,
) -> Result<Value, AppError> {
    let request: Send = parse(args)?;
    let service = app.state::<ChatService>().inner().clone();
    let state = app.state::<ApplicationState>();
    if let Some(root) = request.feedback_run_id {
        if request.retry_of.is_some() || !request.images.is_empty() {
            return Err(AppError::new(
                "invalid_arguments",
                "团队补充只接受文字，不能同时附图或重试运行。",
            ));
        }
        if let Some(action) = request.queue_action {
            let edit = QueueEdit {
                action,
                session_id: request.session_id,
                request_id: request.request_id.to_string(),
                root: root.clone(),
                text: request.text,
            };
            let changed = crate::chat::change_queue(
                app.clone(),
                service,
                edit,
                Some((epoch, request.expected_revision)),
            )
            .await?;
            return Ok(
                json!({"changed":changed,"queueAction":action,"feedbackRunId":root,"requestId":request.request_id}),
            );
        }
        let created = crate::chat::post_feedback(
            app,
            service,
            request.session_id,
            root.clone(),
            request.request_id.to_string(),
            request.text,
            Some((epoch, request.expected_revision)),
        )
        .await?;
        return Ok(json!({"created":created,"feedbackRunId":root}));
    }
    if request.queue_action.is_some() {
        return Err(invalid());
    }
    let session = with_store(&state, move |s| {
        s.external_collaboration_epoch(Some(epoch))?;
        s.dispatch_snapshot()?
            .sessions
            .iter()
            .find(|item| item.id == request.session_id)
            .cloned()
            .ok_or_else(denied)
    })
    .await?;
    let handle = app.clone();
    let started = tauri::async_runtime::spawn_blocking(move || {
        if request.images.len() > hanaloom_core::TURN_IMAGES {
            return Err(invalid());
        }
        let images = request
            .images
            .into_iter()
            .enumerate()
            .map(|(i, image)| {
                let bytes = STANDARD.decode(&image.data).map_err(|_| invalid())?;
                IncomingImage::new(request.request_id, i, image.name, bytes)
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        let input = ChatStart {
            session,
            text: request.text,
            request_id: request.request_id.to_string(),
            expected_revision: request.expected_revision,
            image_ids: IncomingImage::ids(&images)?,
            retry_of: request.retry_of,
        };
        service.start_external(input, epoch, &images, move |id| {
            let _ = handle.emit("chat-changed", id);
        })
    })
    .await
    .map_err(|_| AppError::new("worker", "启动会话时发生错误。"))??;
    let _ = app.emit("state-committed", started.snapshot.revision);
    Ok(json!({"created":started.created,"run":started.run,"revision":started.snapshot.revision}))
}

pub(super) fn check_root(s: &mut Store, root: &str, session: Option<&str>) -> Result<(), AppError> {
    let run = s.chat_run(root)?.ok_or_else(denied)?;
    if run.peer.is_some() || session.is_some_and(|id| run.session_id != id) {
        return Err(denied());
    }
    check_session(s, &run.session_id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Conversation {
    session_id: String,
    view: Option<String>,
    run_id: Option<String>,
    result_run_id: Option<String>,
    before: Option<u32>,
    after: Option<u32>,
    sequence: Option<u32>,
}

pub(super) fn conversation(s: &mut Store, input: Conversation) -> Result<Value, AppError> {
    let Conversation {
        session_id,
        view,
        run_id,
        result_run_id,
        before,
        after,
        sequence,
    } = input;
    let session = session_id.as_str();
    check_session(s, session)?;
    match (
        view.as_deref(),
        run_id.as_deref(),
        result_run_id.as_deref(),
        before,
        after,
        sequence,
    ) {
        (None | Some("page"), None, None, before, None, None) => {
            let mut page = s.chat_page(session, before)?;
            // 本地未发内容与草稿相同，不交给外部客户端。旧授权的队列也不对新授权开放。
            if let Some(items) = &mut page.queued {
                let epoch = s.external_collaboration_epoch(None).ok();
                items.retain(|item| item.external && item.epoch == epoch);
                if items.is_empty() {
                    page.queued = None;
                }
            }
            Ok(json!(page))
        }
        (None | Some("results"), None, Some(root), None, None, None)
        | (Some("results"), Some(root), None, None, None, None) => {
            Ok(json!(s.task_results(session, root)?))
        }
        (Some("activity"), None, None, None, None, None) => {
            Ok(json!({"members":s.task_activity(session)?}))
        }
        (Some("activity"), Some(root), None, None, None, None) => {
            check_root(s, root, Some(session))?;
            Ok(json!({"members":s.round_activity(root)?}))
        }
        (Some("posts"), Some(root), None, None, after, None) => {
            check_root(s, root, Some(session))?;
            let posts = s.team_posts(root, after.unwrap_or_default())?;
            let next = posts
                .last()
                .map(|row| row.sequence)
                .filter(|_| posts.len() == 32);
            Ok(json!({"posts":posts,"nextAfter":next}))
        }
        (Some("deleteScope"), None, None, None, None, None) => {
            Ok(json!({"sessions":s.session_delete_scope(session)?}))
        }
        (Some("locate"), None, None, None, None, Some(sequence)) => {
            Ok(json!({"before":s.history_before(session, sequence)?}))
        }
        _ => Err(AppError::new(
            "invalid_arguments",
            "page 用 before，results 和 posts 需要根 runId，posts 可用 after 翻页，locate 需要 sequence。请勿混用参数。",
        )),
    }
}
