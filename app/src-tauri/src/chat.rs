use hanaloom_core::{AppError, ChatPage, ChatRun, ChatStart, ChatStarted};
use hanaloom_integrations::chat_service::ChatService;
use tauri::{Emitter, State};

#[tauri::command]
pub async fn edit_message_queue(
    app: tauri::AppHandle,
    service: State<'_, ChatService>,
    edit: hanaloom_core::QueueEdit,
) -> Result<bool, AppError> {
    change_queue(app, service.inner().clone(), edit, None).await
}

pub(crate) async fn change_queue(
    app: tauri::AppHandle,
    service: ChatService,
    edit: hanaloom_core::QueueEdit,
    external: Option<(u64, u32)>,
) -> Result<bool, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        service.edit_queue(edit, external, move |id| {
            let _ = app.emit("chat-changed", id);
        })
    })
    .await
    .map_err(|_| AppError::new("worker", "未能更新待发消息，请刷新后查看。"))?
}

#[tauri::command]
pub async fn discussion_feedback(
    app: tauri::AppHandle,
    service: State<'_, ChatService>,
    session_id: String,
    root: String,
    request_id: String,
    text: String,
) -> Result<(), AppError> {
    post_feedback(
        &app,
        service.inner().clone(),
        session_id,
        root,
        request_id,
        text,
        None,
    )
    .await
    .map(|_| ())
}

pub(crate) async fn post_feedback(
    app: &tauri::AppHandle,
    service: ChatService,
    session_id: String,
    root: String,
    request_id: String,
    text: String,
    external: Option<(u64, u32)>,
) -> Result<bool, AppError> {
    let session = session_id.clone();
    let created = tauri::async_runtime::spawn_blocking(move || {
        service.discussion_feedback(&session, &root, &request_id, &text, external)
    })
    .await
    .map_err(|_| AppError::new("worker", "未能发送修改意见。"))??;
    if created {
        let _ = app.emit("chat-changed", session_id);
    }
    Ok(created)
}

#[tauri::command]
pub async fn run_activity(
    state: State<'_, crate::commands::ApplicationState>,
    run_id: String,
    after: u32,
) -> Result<Vec<hanaloom_core::ActivityRow>, AppError> {
    crate::commands::read_store(&state, move |s| s.run_activity(&run_id, after)).await
}

#[tauri::command]
pub async fn team_posts(
    state: State<'_, crate::commands::ApplicationState>,
    root: String,
    after: u32,
) -> Result<Vec<hanaloom_core::TeamPost>, AppError> {
    crate::commands::read_store(&state, move |s| s.team_posts(&root, after)).await
}

#[tauri::command]
pub async fn task_results(
    state: State<'_, crate::commands::ApplicationState>,
    session_id: String,
    root: String,
) -> Result<hanaloom_core::TaskResults, AppError> {
    crate::commands::read_store(&state, move |s| s.task_results(&session_id, &root)).await
}

#[tauri::command]
pub async fn task_activity(
    state: State<'_, crate::commands::ApplicationState>,
    session_id: String,
) -> Result<Vec<hanaloom_core::TaskMemberActivity>, AppError> {
    crate::commands::read_store(&state, move |s| s.task_activity(&session_id)).await
}

#[tauri::command]
pub async fn task_runs(
    state: State<'_, crate::commands::ApplicationState>,
) -> Result<Vec<hanaloom_core::TaskRun>, AppError> {
    crate::commands::read_store(&state, move |s| s.task_runs()).await
}

#[tauri::command]
pub async fn start_task(
    app: tauri::AppHandle,
    service: State<'_, ChatService>,
    session_id: String,
    expected_revision: u32,
) -> Result<ChatStarted, AppError> {
    start_saved_task(
        &app,
        service.inner().clone(),
        session_id,
        expected_revision,
        None,
    )
    .await
}

pub(crate) async fn start_saved_task(
    app: &tauri::AppHandle,
    service: ChatService,
    session_id: String,
    revision: u32,
    epoch: Option<u64>,
) -> Result<ChatStarted, AppError> {
    let handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        service.start_task(&session_id, revision, epoch, move |id| {
            let _ = handle.emit("chat-changed", id);
        })
    })
    .await
    .map_err(|_| AppError::new("worker", "启动任务失败，请刷新后查看运行记录。"))??;
    let _ = app.emit("state-committed", result.snapshot.revision);
    Ok(result)
}

#[tauri::command]
pub async fn agent_flow(
    service: State<'_, ChatService>,
    root: String,
    after: Option<u32>,
    before: Option<u32>,
) -> Result<hanaloom_core::AgentFlow, AppError> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.agent_flow(&root, after, before))
        .await
        .map_err(|_| AppError::new("worker", "无法读取本轮协作记录。"))?
}

#[tauri::command]
pub async fn session_usage(
    state: State<'_, crate::commands::ApplicationState>,
    session_id: String,
) -> Result<hanaloom_core::SessionUsage, AppError> {
    crate::commands::read_store(&state, move |store| store.session_usage(&session_id)).await
}

#[tauri::command]
pub async fn member_inspection(
    state: State<'_, crate::commands::ApplicationState>,
    session_id: String,
    member_id: String,
    run_id: Option<String>,
) -> Result<hanaloom_core::MemberInspection, AppError> {
    crate::commands::read_store(&state, move |store| {
        store.member_inspection(&session_id, &member_id, run_id.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn chat_page(
    state: State<'_, crate::commands::ApplicationState>,
    session_id: String,
    before: Option<u32>,
) -> Result<ChatPage, AppError> {
    crate::commands::read_store(&state, move |store| store.chat_page(&session_id, before)).await
}

#[tauri::command]
pub fn chat_preview(service: State<'_, ChatService>, run_id: String) -> Option<String> {
    service.preview(&run_id)
}

#[tauri::command]
pub async fn chat_start(
    app: tauri::AppHandle,
    service: State<'_, ChatService>,
    input: ChatStart,
) -> Result<ChatStarted, AppError> {
    let service = service.inner().clone();
    let notify = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        service.start(input, move |id| {
            let _ = notify.emit("chat-changed", id);
        })
    })
    .await
    .map_err(|_| AppError::new("worker", "启动会话失败，请刷新后确认运行状态。"))??;
    let _ = app.emit("state-committed", result.snapshot.revision);
    Ok(result)
}

#[tauri::command]
pub async fn chat_cancel(
    app: tauri::AppHandle,
    service: State<'_, ChatService>,
    run_id: String,
    group: Option<bool>,
) -> Result<ChatRun, AppError> {
    let service = service.inner().clone();
    cancel_run(&app, move || {
        if group.unwrap_or(false) {
            service.cancel_group(&run_id)
        } else {
            service.cancel(&run_id)
        }
    })
    .await
}

#[tauri::command]
pub fn preview_prompt(
    member: hanaloom_core::Member,
    preset: hanaloom_core::TeamPrompt,
    prompts: hanaloom_core::SessionPrompts,
) -> Result<String, AppError> {
    hanaloom_core::resolve_prompt(&member, &preset, &prompts)
}

pub(crate) async fn cancel_run(
    app: &tauri::AppHandle,
    cancel: impl FnOnce() -> Result<ChatRun, AppError> + Send + 'static,
) -> Result<ChatRun, AppError> {
    let run = tauri::async_runtime::spawn_blocking(cancel)
        .await
        .map_err(|_| AppError::new("worker", "停止请求未完成，请刷新运行状态。"))??;
    let _ = app.emit("chat-changed", run.root_session());
    Ok(run)
}
