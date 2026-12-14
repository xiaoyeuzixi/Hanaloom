use crate::commands::{ApplicationState, with_store};
use hanaloom_core::{
    AppError,
    git_work::workspace::{WorkspaceQuery, WorkspaceRead, WorkspaceResult},
};
use tauri::State;
use tauri::{Emitter, Manager};

fn run_directory(app: &tauri::AppHandle) -> Result<std::path::PathBuf, AppError> {
    app.path()
        .app_local_data_dir()
        .map(|p| p.join("runs"))
        .map_err(|_| AppError::new("workspace", "无法定位应用的运行目录。"))
}

pub(crate) async fn execute(
    app: &tauri::AppHandle,
    read: WorkspaceRead,
) -> Result<WorkspaceResult, AppError> {
    let data = run_directory(app)?;
    tauri::async_runtime::spawn_blocking(move || read.execute(&data))
        .await
        .map_err(|_| AppError::new("workspace", "工作区读取中断，请刷新。"))?
}

pub(crate) async fn finish_action(
    app: &tauri::AppHandle,
    session: String,
    location: Option<WorkspaceRead>,
) -> Result<(), AppError> {
    let Some(location) = location else {
        let _ = app.emit("workspace-changed", session);
        return Ok(());
    };
    let data = run_directory(app)?;
    let error = || AppError::new("open_folder", "无法在系统文件管理器中打开此位置。");
    tauri::async_runtime::spawn_blocking(move || {
        let path = location.location(&data)?;
        if path.is_dir() {
            tauri_plugin_opener::open_path(path, None::<&str>)
        } else {
            tauri_plugin_opener::reveal_item_in_dir(path)
        }
        .map_err(|_| error())
    })
    .await
    .map_err(|_| error())?
}

#[tauri::command]
pub async fn workspace_read(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    session_id: String,
    root: Option<String>,
    query: WorkspaceQuery,
) -> Result<WorkspaceResult, AppError> {
    let read = with_store(&state, move |s| {
        s.workspace_read(&session_id, root.as_deref(), query)
    })
    .await?;
    execute(&app, read).await
}

#[tauri::command]
pub async fn workspace_action(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    session_id: String,
    project_id: String,
    action: hanaloom_core::git_work::workspace::WorkspaceAction,
) -> Result<(), AppError> {
    let session = session_id.clone();
    let location = with_store(&state, move |store| {
        store.workspace_action(&session_id, &project_id, action)
    })
    .await?;
    finish_action(&app, session, location).await
}
