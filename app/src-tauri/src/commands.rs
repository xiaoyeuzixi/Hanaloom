use hanabi_core::{AppError, Command, Mutation, Snapshot, Store, Theme};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};

pub struct ApplicationState(
    pub Arc<Mutex<Result<Store, AppError>>>,
    pub Result<Arc<hanabi_core::ReadStore>, AppError>,
);

pub(crate) fn apply_window_theme(app: &tauri::AppHandle, theme: Theme) {
    let native_theme = match theme {
        Theme::Light => tauri::Theme::Light,
        Theme::Dark => tauri::Theme::Dark,
    };
    for label in ["main", crate::guide::LABEL] {
        if let Some(window) = app.get_webview_window(label) {
            // 标题栏由操作系统绘制，需跟随已保存的应用外观重新着色。
            let _ = window.set_theme(Some(native_theme));
        }
    }
    let _ = app.emit_to(crate::guide::LABEL, "guide-theme", theme);
}

pub(crate) fn apply_mutation(
    app: &tauri::AppHandle,
    store: &mut Store,
    mutation: Mutation,
) -> Result<(Snapshot, Vec<hanabi_core::DeletionEntry>), AppError> {
    let changes_theme = matches!(mutation.command, Command::SetTheme { .. });
    #[cfg(windows)]
    let changes_desktop = matches!(mutation.command, Command::SetDesktopTools { .. });
    #[cfg(windows)]
    let archives = matches!(
        mutation.command,
        Command::SetSessionArchived { archived: true, .. }
            | Command::SetProjectArchived { archived: true, .. }
    );
    let (committed, removed) = store.apply_with_removed_sessions(mutation)?;
    #[cfg(windows)]
    if changes_desktop {
        app.state::<crate::desktop::DesktopControl>()
            .set_enabled(committed.desktop_tools.desktop_control);
        app.state::<crate::browser::BrowserControl>()
            .configure(committed.desktop_tools);
    }
    #[cfg(windows)]
    if archives && let Some(desktop) = app.try_state::<crate::desktop::DesktopControl>() {
        desktop.prune_archived(store);
        app.state::<crate::browser::BrowserControl>()
            .prune_archived(store);
    }
    // 在释放状态锁前将外观变更排入窗口事件循环，避免不同入口倒序着色。
    if changes_theme {
        apply_window_theme(app, committed.theme);
    }
    Ok((committed, removed))
}

pub(crate) async fn with_store<T: Send + 'static>(
    state: &ApplicationState,
    operation: impl FnOnce(&mut Store) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let shared = Arc::clone(&state.0);
    // SQLite 与文件系统访问放入阻塞任务，避免占用窗口事件线程。
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = shared
            .lock()
            .map_err(|_| AppError::new("state", "状态服务暂不可用，请重启应用。"))?;
        let store = guard.as_mut().map_err(|e| e.clone())?;
        operation(store)
    })
    .await
    .map_err(|_| AppError::new("worker", "后台操作未完成，请重试。"))?
}

pub(crate) async fn read_store<T: Send + 'static>(
    state: &ApplicationState,
    operation: impl FnOnce(&Store) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let database = state.1.clone()?;
    tauri::async_runtime::spawn_blocking(move || database.read(operation))
        .await
        .map_err(|_| AppError::new("worker", "读取本地数据失败，请重试。"))?
}

#[tauri::command]
pub async fn snapshot(
    state: State<'_, ApplicationState>,
    known_revision: Option<u32>,
) -> Result<Option<Snapshot>, AppError> {
    read_store(&state, move |store| {
        store.snapshot_if_changed(known_revision)
    })
    .await
}

#[tauri::command]
pub async fn session_delete_scope(
    state: State<'_, ApplicationState>,
    session_id: String,
) -> Result<Vec<hanabi_core::DeletionEntry>, AppError> {
    read_store(&state, move |store| store.session_delete_scope(&session_id)).await
}

#[tauri::command]
pub async fn history_before(
    state: State<'_, ApplicationState>,
    session_id: String,
    sequence: u32,
) -> Result<Option<u32>, AppError> {
    read_store(&state, move |store| {
        store.history_before(&session_id, sequence)
    })
    .await
}

#[tauri::command]
pub async fn history_search(
    state: State<'_, ApplicationState>,
    input: hanabi_core::HistoryQuery,
    archived: bool,
    sessions: Option<Vec<String>>,
) -> Result<hanabi_core::HistoryResults, AppError> {
    read_store(&state, move |store| {
        store.search_history(&input, archived, sessions.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn open_project_folder(
    state: State<'_, ApplicationState>,
    project_id: String,
) -> Result<(), AppError> {
    let folder = read_store(&state, move |store| store.project_folder(&project_id)).await?;
    reveal_project(folder).await
}

pub(crate) async fn reveal_project(folder: std::path::PathBuf) -> Result<(), AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        if !folder.is_dir() {
            return Err(AppError::new(
                "project_missing",
                "项目文件夹已移动或不可访问。",
            ));
        }
        tauri_plugin_opener::open_path(&folder, None::<&str>)
            .map_err(|_| AppError::new("open_folder", "无法打开项目文件夹。"))
    })
    .await
    .map_err(|_| AppError::new("worker", "打开项目文件夹失败。"))?
}

#[tauri::command]
pub async fn usage_overview(
    state: State<'_, ApplicationState>,
) -> Result<hanabi_core::UsageOverview, AppError> {
    read_store(&state, Store::usage_overview).await
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub enum MutationReply {
    Full(Box<Snapshot>),
    Navigation(serde_json::Value),
}

fn navigation_only(command: &Command) -> bool {
    matches!(
        command,
        Command::Navigate { .. }
            | Command::SetSettingsTab { .. }
            | Command::OpenSession { .. }
            | Command::NewChat { .. }
    )
}

fn mutation_reply(state: Snapshot, base: Option<u32>) -> MutationReply {
    // 允许从原位置跨修订打开会话。中间有其他提交时必须补齐完整状态。
    if base.and_then(|revision| revision.checked_add(1)) != Some(state.revision) {
        return MutationReply::Full(Box::new(state));
    }
    MutationReply::Navigation(serde_json::json!({
        "revision": state.revision,
        "view": state.view,
        "settingsTab": state.settings_tab,
        "activeProjectId": state.active_project_id,
        "activeSessionId": state.active_session_id,
        "chatDraft": state.chat_draft,
    }))
}

#[tauri::command]
pub async fn mutate(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    mutation: Mutation,
    compact: Option<bool>,
) -> Result<MutationReply, AppError> {
    if matches!(
        mutation.command,
        hanabi_core::Command::SaveProvider { .. }
            | hanabi_core::Command::SetSearchConnection { .. }
            | hanabi_core::Command::RemoveProvider { .. }
            | hanabi_core::Command::RecordToolOperation { .. }
            | hanabi_core::Command::ActivateTool { .. }
            | hanabi_core::Command::RecordToolUpdates { .. }
            | hanabi_core::Command::RemoveToolInstallation { .. }
    ) {
        return Err(AppError::new(
            "service_required",
            "模型配置必须通过凭据服务保存。",
        ));
    }
    let base = (compact == Some(true) && navigation_only(&mutation.command))
        .then_some(mutation.expected_revision);
    let runtime = app.clone();
    let (committed, removed) = with_store(&state, move |store| {
        apply_mutation(&runtime, store, mutation)
    })
    .await?;
    publish_mutation(&app, committed.revision, removed);
    Ok(mutation_reply(committed, base))
}

pub(crate) fn publish_mutation(
    app: &tauri::AppHandle,
    revision: u32,
    removed: Vec<hanabi_core::DeletionEntry>,
) {
    // 通知失败不伪报事务失败；窗口重新聚焦时会按持久版本补读。
    let _ = app.emit("state-committed", revision);
    if !removed.is_empty() {
        #[cfg(windows)]
        if let Some(desktop) = app.try_state::<crate::desktop::DesktopControl>() {
            let browser = app.state::<crate::browser::BrowserControl>();
            for entry in &removed {
                desktop.clear(&entry.id);
                browser.clear(&entry.id);
            }
        }
        let _ = app.emit("session-records-removed", &removed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_round_trip_clears_old_focus_and_recovers_missed_commits() {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let mut previous = store.snapshot().unwrap();
        for command in [
            Command::NewChat { project_id: None },
            Command::SetSettingsTab {
                tab: Some(hanabi_core::SettingsTab::Models),
            },
            Command::Navigate {
                view: hanabi_core::View::Sessions,
            },
        ] {
            assert!(navigation_only(&command));
            let revision = previous.revision;
            let next = store
                .apply(Mutation {
                    expected_revision: revision,
                    command,
                })
                .unwrap();
            let mut client = serde_json::to_value(&previous).unwrap();
            let update =
                serde_json::to_value(mutation_reply(next.clone(), Some(revision))).unwrap();
            assert!(update.get("sessions").is_none());
            client
                .as_object_mut()
                .unwrap()
                .extend(update.as_object().unwrap().clone());
            assert_eq!(client, serde_json::to_value(&next).unwrap());
            previous = next;
        }
        for base in [None, Some(0)] {
            assert_eq!(
                serde_json::to_value(mutation_reply(previous.clone(), base)).unwrap(),
                serde_json::to_value(&previous).unwrap()
            );
        }
    }
}
