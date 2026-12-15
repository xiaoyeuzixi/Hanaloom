mod transport;

use crate::commands::{ApplicationState, with_store};
use hanaloom_core::{AppError, AppUpdateAction, AppUpdateSnapshot, AppUpdateStatus, Store};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{Emitter, Manager};
use tauri_plugin_updater::Update;
use tokio::sync::oneshot;
use transport::{Channel, RELEASES, VerifiedInstaller, cache_error};
use uuid::Uuid;
use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};

const CHECK_INTERVAL: u32 = 24 * 60 * 60;
pub(crate) const RESTART_ARG: &str = "--hanaloom-updated";

#[derive(Clone, Serialize, Deserialize)]
struct Preferences {
    automatic: bool,
    checked_at: Option<u32>,
    remind_at: Option<u32>,
    attempted: Option<InstallAttempt>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            automatic: true,
            checked_at: None,
            remind_at: None,
            attempted: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct InstallAttempt {
    id: Uuid,
    version: String,
}

struct State {
    view: AppUpdateSnapshot,
    preferences: Preferences,
    candidate: Option<Update>,
    downloaded: Option<VerifiedInstaller>,
    cancel: Option<oneshot::Sender<()>>,
}

#[derive(Clone)]
pub(crate) struct AppUpdates {
    state: Arc<Mutex<State>>,
    settings: PathBuf,
    cache: PathBuf,
    channel: Option<Channel>,
}

fn now() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(u32::MAX.into()) as u32
}

impl AppUpdates {
    pub fn load(app: &tauri::AppHandle, data: &Path) -> (Self, bool) {
        let settings = data.join("app-updates.json");
        let cache = data.join("update-cache");
        let channel = Channel::load(app);
        let mut preferences = read_preferences(&settings);
        let resuming = preferences.attempted.is_some();
        let version = app.package_info().version.to_string();
        let mut view = AppUpdateSnapshot {
            version,
            release_page: RELEASES.into(),
            status: if channel.is_some() {
                AppUpdateStatus::Idle
            } else {
                AppUpdateStatus::Closed
            },
            automatic: preferences.automatic,
            checked_at: preferences.checked_at,
            operation_id: None,
            update_version: None,
            notes: None,
            received: 0,
            total: None,
            notify: false,
            install_requested: false,
            installed_version: None,
            error: None,
            sequence: 0,
        };
        if let Some(attempt) = &preferences.attempted {
            if attempt.version == view.version {
                view.installed_version = Some(view.version.clone());
            } else {
                view.error = Some(AppError::new(
                    "update_incomplete",
                    "上次安装未完成，可以重新检查并安装。",
                ));
            }
            let cleanup = fs::remove_file(installer_path(&cache, attempt.id));
            if cleanup.is_ok()
                || cleanup.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            {
                preferences.attempted = None;
                let _ = save_preferences(&settings, &preferences);
            }
        }
        // 窗口被系统关闭时临时文件可能来不及析构。只清理本服务生成的文件。
        for entry in fs::read_dir(&cache).into_iter().flatten().flatten() {
            let managed = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_suffix("-setup.exe"))
                .and_then(|id| Uuid::parse_str(id).ok());
            if managed.is_some_and(|id| {
                preferences
                    .attempted
                    .as_ref()
                    .is_none_or(|attempt| attempt.id != id)
            }) {
                let _ = fs::remove_file(entry.path());
            }
        }
        (
            Self {
                state: Arc::new(Mutex::new(State {
                    view,
                    preferences,
                    candidate: None,
                    downloaded: None,
                    cancel: None,
                })),
                settings,
                cache,
                channel,
            },
            resuming,
        )
    }

    pub fn busy(&self) -> bool {
        self.state.lock().is_ok_and(|state| {
            matches!(
                state.view.status,
                AppUpdateStatus::Checking
                    | AppUpdateStatus::Downloading
                    | AppUpdateStatus::Installing
            )
        })
    }

    pub fn check_at_startup(&self, app: &tauri::AppHandle) {
        if self.channel.is_none() {
            return;
        }
        let (app, service) = (app.clone(), self.clone());
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let state = app.state::<ApplicationState>();
            let handle = app.clone();
            let _ = with_store(&state, move |_| {
                let mut state = service.state.lock().map_err(|_| cache_error())?;
                if state.preferences.automatic
                    && state.view.status == AppUpdateStatus::Idle
                    && state
                        .preferences
                        .checked_at
                        .is_none_or(|last| now().saturating_sub(last) >= CHECK_INTERVAL)
                {
                    service.check(&handle, &mut state)?;
                }
                Ok(())
            })
            .await;
        });
    }

    fn check(&self, app: &tauri::AppHandle, state: &mut State) -> Result<(), AppError> {
        if matches!(
            state.view.status,
            AppUpdateStatus::Checking
                | AppUpdateStatus::Downloading
                | AppUpdateStatus::Ready
                | AppUpdateStatus::Installing
        ) {
            return Ok(());
        }
        let channel = self.channel.clone().ok_or_else(closed)?;
        let id = Uuid::new_v4().to_string();
        self.preference(state, |prefs| prefs.checked_at = Some(now()))?;
        state.candidate = None;
        state.view.operation_id = Some(id.clone());
        state.view.status = AppUpdateStatus::Checking;
        state.view.error = None;
        state.view.update_version = None;
        state.view.notes = None;
        state.view.notify = false;
        state.view.received = 0;
        state.view.total = None;
        publish(app, state);
        let (app, service) = (app.clone(), self.clone());
        tauri::async_runtime::spawn(async move {
            let result = channel.check(&app).await;
            let Ok(mut state) = service.state.lock() else {
                return;
            };
            if state.view.operation_id.as_ref() != Some(&id) {
                return;
            }
            match result {
                Ok(Some(update)) => {
                    state.view.update_version = Some(update.version.clone());
                    // 与签名构建的 24 KiB 上限一致，避免把后一种语言的说明截断。
                    state.view.notes = update
                        .body
                        .as_deref()
                        .map(|body| body[..body.floor_char_boundary(24 * 1024)].to_owned());
                    state.candidate = Some(update);
                    state.view.status = AppUpdateStatus::Available;
                    state.view.notify = state
                        .preferences
                        .remind_at
                        .is_none_or(|until| until <= now());
                }
                Ok(None) => state.view.status = AppUpdateStatus::Current,
                Err(error) => {
                    state.view.status = AppUpdateStatus::Failed;
                    state.view.error = Some(error);
                }
            }
            publish(&app, &mut state);
        });
        Ok(())
    }

    fn preference(
        &self,
        state: &mut State,
        change: impl FnOnce(&mut Preferences),
    ) -> Result<(), AppError> {
        let mut next = state.preferences.clone();
        change(&mut next);
        save_preferences(&self.settings, &next)?;
        state.view.automatic = next.automatic;
        state.view.checked_at = next.checked_at;
        state.preferences = next;
        Ok(())
    }

    fn download(&self, app: &tauri::AppHandle, state: &mut State) -> Result<(), AppError> {
        if state.view.status == AppUpdateStatus::Downloading {
            return Ok(());
        }
        if state.view.status != AppUpdateStatus::Available {
            return Err(stale());
        }
        let channel = self.channel.clone().ok_or_else(closed)?;
        let update = state.candidate.clone().ok_or_else(stale)?;
        let (cancel, cancelled) = oneshot::channel();
        let id = Uuid::new_v4();
        let key = id.to_string();
        state.cancel = Some(cancel);
        state.view.operation_id = Some(key.clone());
        state.view.status = AppUpdateStatus::Downloading;
        state.view.received = 0;
        state.view.total = None;
        state.view.error = None;
        state.view.notify = false;
        publish(app, state);
        let (app, service) = (app.clone(), self.clone());
        tauri::async_runtime::spawn(async move {
            let mut previous: Option<Instant> = None;
            let progress = |received, total| {
                let clock = Instant::now();
                if previous
                    .is_some_and(|stamp| clock.duration_since(stamp) < Duration::from_millis(180))
                    && total != Some(received)
                {
                    return;
                }
                previous = Some(clock);
                if let Ok(mut state) = service.state.lock()
                    && downloading(&state, &key)
                {
                    state.view.received = received;
                    state.view.total = total;
                    publish(&app, &mut state);
                }
            };
            let result = tokio::select! {
                biased;
                _ = cancelled => return,
                result = channel.download(update, service.cache.clone(), id, progress) => result,
            };
            if let Ok(mut state) = service.state.lock()
                && downloading(&state, &key)
            {
                state.cancel = None;
                match result {
                    Ok(path) => {
                        state.downloaded = Some(path);
                        state.view.status = AppUpdateStatus::Ready;
                        state.view.notify = state
                            .preferences
                            .remind_at
                            .is_none_or(|until| until <= now());
                    }
                    Err(error) => {
                        state.view.status = AppUpdateStatus::Available;
                        state.view.error = Some(error);
                    }
                }
                publish(&app, &mut state);
            }
        });
        Ok(())
    }

    fn install(
        &self,
        app: &tauri::AppHandle,
        state: &mut State,
        store: &Store,
    ) -> Result<(), AppError> {
        if !matches!(
            tauri::utils::platform::bundle_type(),
            Some(tauri::utils::config::BundleType::Nsis)
        ) {
            return Err(AppError::new(
                "update_portable",
                "请从 GitHub 下载 Windows 安装包，再从已安装版本更新。",
            ));
        }
        crate::lifecycle::require_idle(store)?;
        if crate::mcp::has_uncommitted_input(app) {
            return Err(AppError::new(
                "update_dirty",
                "请先保存或关闭正在编辑的内容，再安装更新。",
            ));
        }
        let update = state.candidate.as_ref().ok_or_else(stale)?;
        let installer = state
            .downloaded
            .as_ref()
            .ok_or_else(stale)?
            .path()
            .to_path_buf();
        let id = state
            .view
            .operation_id
            .as_deref()
            .and_then(|key| Uuid::parse_str(key).ok())
            .ok_or_else(stale)?;
        let attempt = InstallAttempt {
            id,
            version: update.version.clone(),
        };
        let previous = state.preferences.attempted.clone();
        self.preference(state, |prefs| prefs.attempted = Some(attempt))?;
        let launched = Command::new(&installer)
            .args([
                "/P",
                "/UPDATE",
                "/R",
                &format!("/HANALOOM-WAIT={}", std::process::id()),
                "/ARGS",
                RESTART_ARG,
            ])
            .current_dir(&self.cache)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if launched.is_err() {
            self.preference(state, |prefs| prefs.attempted = previous)?;
            return Err(AppError::new(
                "update_launch",
                "无法打开安装程序，当前版本仍可使用。",
            ));
        }
        if let Some(installer) = &mut state.downloaded {
            installer.preserve();
        }
        state.view.status = AppUpdateStatus::Installing;
        state.view.install_requested = false;
        state.view.error = None;
        publish(app, state);
        Ok(())
    }
}

fn installer_path(cache: &Path, id: Uuid) -> PathBuf {
    cache.join(format!("{id}-setup.exe"))
}

fn read_preferences(path: &Path) -> Preferences {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn installation_running(data: &Path) -> bool {
    let prefs = read_preferences(&data.join("app-updates.json"));
    let Some(attempt) = prefs.attempted else {
        return false;
    };
    let path = installer_path(&data.join("update-cache"), attempt.id);
    // 安装交接期间先由旧进程、再由 Windows 的安装程序映像持有此文件。
    OpenOptions::new()
        .write(true)
        .open(path)
        .is_err_and(|error| {
            error.raw_os_error().is_some_and(|code| {
                matches!(code as u32, ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
            })
        })
}

fn downloading(state: &State, id: &str) -> bool {
    state.view.operation_id.as_deref() == Some(id)
        && state.view.status == AppUpdateStatus::Downloading
}

fn save_preferences(path: &Path, preferences: &Preferences) -> Result<(), AppError> {
    let parent = path.parent().ok_or_else(cache_error)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| cache_error())?;
    serde_json::to_writer(&mut file, preferences).map_err(|_| cache_error())?;
    file.as_file().sync_all().map_err(|_| cache_error())?;
    file.persist(path).map_err(|_| cache_error())?;
    Ok(())
}

fn publish(app: &tauri::AppHandle, state: &mut State) {
    state.view.sequence = state.view.sequence.saturating_add(1);
    let _ = app.emit("app-update-changed", &state.view);
}

fn closed() -> AppError {
    AppError::new("update_closed", "更新通道尚未开放。")
}

fn stale() -> AppError {
    AppError::new("update_stale", "更新记录已变化，请查看当前版本状态后重试。")
}

pub(crate) async fn operate(
    app: &tauri::AppHandle,
    action: AppUpdateAction,
    external: bool,
) -> Result<AppUpdateSnapshot, AppError> {
    let service = app.state::<AppUpdates>().inner().clone();
    let shared = app.state::<ApplicationState>().0.clone();
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // 安装与接收新任务串行，只有本地窗口明确确认后才安排退出。
        let mut gate = shared.lock().map_err(|_| cache_error())?;
        let store = gate.as_ref().map_err(Clone::clone)?;
        if external {
            if matches!(action, AppUpdateAction::Inspect) {
                store.require_external_access()?;
            } else {
                store.require_external_collaboration()?;
            }
            if matches!(action, AppUpdateAction::Install { .. }) {
                return Err(AppError::new(
                    "update_confirmation",
                    "请在 Hanaloom 主窗口确认安装。",
                ));
            }
        }
        let mut state = service.state.lock().map_err(|_| cache_error())?;
        if !matches!(action, AppUpdateAction::Inspect) && service.channel.is_none() {
            return Err(closed());
        }
        match &action {
            AppUpdateAction::Inspect => (),
            AppUpdateAction::Check => service.check(&handle, &mut state)?,
            AppUpdateAction::SetAutomatic { enabled } => {
                service.preference(&mut state, |prefs| prefs.automatic = *enabled)?;
                publish(&handle, &mut state);
            }
            AppUpdateAction::RemindLater { operation_id }
            | AppUpdateAction::Download { operation_id }
            | AppUpdateAction::Cancel { operation_id }
            | AppUpdateAction::RequestInstall { operation_id }
            | AppUpdateAction::Install { operation_id } => {
                if state.view.operation_id.as_deref() != Some(operation_id.as_str()) {
                    return Err(stale());
                }
                match action {
                    AppUpdateAction::RemindLater { .. }
                        if matches!(
                            state.view.status,
                            AppUpdateStatus::Available | AppUpdateStatus::Ready
                        ) =>
                    {
                        service.preference(&mut state, |prefs| {
                            prefs.remind_at = Some(now().saturating_add(CHECK_INTERVAL))
                        })?;
                        state.view.notify = false;
                        state.view.install_requested = false;
                        publish(&handle, &mut state);
                    }
                    AppUpdateAction::Download { .. } => service.download(&handle, &mut state)?,
                    AppUpdateAction::Cancel { .. } => {
                        if let Some(cancel) = state.cancel.take() {
                            let _ = cancel.send(());
                            state.view.status = AppUpdateStatus::Available;
                            state.view.received = 0;
                            state.view.total = None;
                            publish(&handle, &mut state);
                        } else {
                            return Err(stale());
                        }
                    }
                    AppUpdateAction::RequestInstall { .. }
                        if state.view.status == AppUpdateStatus::Ready =>
                    {
                        state.view.install_requested = true;
                        publish(&handle, &mut state);
                    }
                    AppUpdateAction::Install { .. }
                        if state.view.status == AppUpdateStatus::Ready =>
                    {
                        service.install(&handle, &mut state, store)?;
                        let result = state.view.clone();
                        let previous =
                            std::mem::replace(&mut *gate, Err(crate::lifecycle::exiting()));
                        drop(gate);
                        drop(previous);
                        drop(state);
                        handle.exit(0);
                        return Ok(result);
                    }
                    _ => return Err(stale()),
                }
            }
        }
        Ok(state.view.clone())
    })
    .await
    .map_err(|_| cache_error())?
}

#[tauri::command]
pub(crate) async fn app_update(
    app: tauri::AppHandle,
    action: AppUpdateAction,
) -> Result<AppUpdateSnapshot, AppError> {
    operate(&app, action, false).await
}
