use crate::commands::{ApplicationState, with_store};
use hanaloom_core::{
    AppError, Command, Mutation, RuntimeEntry, Snapshot, Store, ToolInstallation, ToolOperation,
    ToolOperationKind, ToolOutcome,
};
use hanaloom_integrations::{installer, tool_lifecycle};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{Emitter, Manager, State, async_runtime::JoinHandle};
use uuid::Uuid;

#[derive(Clone)]
pub struct ToolState {
    pub directory: PathBuf,
    jobs: Arc<Mutex<HashMap<String, ToolJob>>>,
    checking: Arc<AtomicBool>,
}

struct ToolJob {
    id: String,
    cancel: Option<Arc<AtomicBool>>,
}

impl ToolState {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            jobs: Arc::new(Mutex::new(HashMap::new())),
            checking: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn checking_updates(&self) -> bool {
        self.checking.load(Ordering::Acquire)
    }

    pub(crate) fn signal_exit(&self) {
        if let Ok(jobs) = self.jobs.lock() {
            for cancel in jobs.values().filter_map(|job| job.cancel.as_ref()) {
                cancel.store(true, Ordering::Release);
            }
        }
    }

    pub(crate) fn cancel_install(
        &self,
        runtime_id: &str,
        operation_id: Option<&str>,
    ) -> Result<bool, AppError> {
        let jobs = self
            .jobs
            .lock()
            .map_err(|_| AppError::new("state", "安装服务暂不可用。"))?;
        if let Some(cancel) = jobs
            .get(runtime_id)
            .filter(|job| operation_id.is_none_or(|id| id == job.id))
            .and_then(|job| job.cancel.as_ref())
        {
            cancel.store(true, Ordering::Relaxed);
            return Ok(true);
        }
        Ok(false)
    }
}

pub fn recover(store: &mut Store) -> Result<(), AppError> {
    store.observe_local_tools(hanaloom_integrations::catalog::scan_local_tools().1)?;
    let pending = store
        .snapshot()?
        .tool_operations
        .into_iter()
        .filter(|o| !o.finished)
        .collect::<Vec<_>>();
    for mut operation in pending {
        operation.finished = true;
        operation.phase = "interrupted".into();
        operation.message = "上次工具操作已中断，可重新安装或更新。".into();
        operation.error_code = Some("interrupted".into());
        let revision = store.snapshot()?.revision;
        store.apply(Mutation {
            expected_revision: revision,
            command: Command::RecordToolOperation { operation },
        })?;
    }
    Ok(())
}

pub(crate) async fn detect_tools(
    app: &tauri::AppHandle,
) -> Result<(Snapshot, Vec<RuntimeEntry>), AppError> {
    let (runtimes, local) =
        tauri::async_runtime::spawn_blocking(hanaloom_integrations::catalog::scan_local_tools)
            .await
            .map_err(|_| AppError::new("worker", "检测本机 Agent 工具未完成。"))?;
    let (snapshot, changed) = with_store(&app.state::<ApplicationState>(), move |store| {
        store.observe_local_tools(local)
    })
    .await?;
    if changed {
        let _ = app.emit("state-committed", snapshot.revision);
    }
    let catalog = tool_lifecycle::resolve_catalog(&snapshot, runtimes);
    Ok((snapshot, catalog))
}

fn commit(
    shared: &Arc<Mutex<Result<Store, AppError>>>,
    app: &tauri::AppHandle,
    write: impl FnOnce(&mut Store) -> Result<Snapshot, AppError>,
) -> Result<Snapshot, AppError> {
    let mut guard = shared
        .lock()
        .map_err(|_| AppError::new("state", "状态服务暂不可用。"))?;
    let store = guard.as_mut().map_err(|e| e.clone())?;
    let snapshot = write(store)?;
    let _ = app.emit("state-committed", snapshot.revision);
    Ok(snapshot)
}

fn record_tool_operation(
    store: &mut Store,
    operation: ToolOperation,
) -> Result<Snapshot, AppError> {
    let revision = store.snapshot()?.revision;
    store.apply(Mutation {
        expected_revision: revision,
        command: Command::RecordToolOperation { operation },
    })
}

#[tauri::command]
pub async fn check_tool_updates(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    force: bool,
) -> Result<Snapshot, AppError> {
    if let Some(worker) = start_update_check(&app, force, false).await? {
        return worker
            .await
            .map_err(|_| AppError::new("worker", "工具版本检查未完成，请重试。"))?;
    }
    with_store(&state, |store| store.snapshot()).await
}

#[tauri::command]
pub fn tool_updates_checking(tools: State<'_, ToolState>) -> bool {
    tools.checking_updates()
}

pub(crate) async fn start_update_check(
    app: &tauri::AppHandle,
    force: bool,
    external: bool,
) -> Result<Option<JoinHandle<Result<Snapshot, AppError>>>, AppError> {
    let state = app.state::<ApplicationState>();
    let checking = Arc::clone(&app.state::<ToolState>().checking);
    let shared = Arc::clone(&state.0);
    let app = app.clone();
    with_store(&state, move |store| {
        if external {
            store.require_external_collaboration()?;
        }
        let snapshot = store.snapshot()?;
        if checking.swap(true, Ordering::AcqRel) {
            return Ok(None);
        }
        let _ = app.emit("tool-update-check-changed", ());
        Ok(Some(tauri::async_runtime::spawn_blocking(move || {
            // 无论线程正常返回还是提前失败，都允许之后重新检查。
            struct Reset(Arc<AtomicBool>, tauri::AppHandle);
            impl Drop for Reset {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                    let _ = self.1.emit("tool-update-check-changed", ());
                }
            }
            let _reset = Reset(checking, app.clone());
            let mut updates = tool_lifecycle::check_updates(&snapshot, force);
            let mut guard = shared
                .lock()
                .map_err(|_| AppError::new("state", "状态服务暂不可用。"))?;
            let store = guard.as_mut().map_err(|e| e.clone())?;
            if external {
                store.require_external_collaboration()?;
            }
            let current = store.snapshot()?;
            let runtimes = tool_lifecycle::installed_catalog(&current);
            // 安装期间或当前版本改变后，迟到的旧比较结果不能覆盖新状态。
            updates.retain(|u| {
                runtimes.iter().any(|r| {
                    r.id == u.runtime_id
                        && r.installed
                        && r.installed_version == u.installed_version
                }) && !current
                    .tool_operations
                    .iter()
                    .any(|o| o.runtime_id == u.runtime_id && !o.finished)
            });
            if updates.is_empty() {
                return Ok(current);
            }
            let result = store.apply(Mutation {
                expected_revision: current.revision,
                command: Command::RecordToolUpdates { updates },
            })?;
            let _ = app.emit("state-committed", result.revision);
            Ok(result)
        })))
    })
    .await
}

#[tauri::command]
pub async fn install_tool(
    app: tauri::AppHandle,
    expected_revision: u32,
    runtime_id: String,
    repair_only: Option<bool>,
) -> Result<Snapshot, AppError> {
    start_tool_operation(
        &app,
        expected_revision,
        runtime_id,
        ToolOperationKind::Install,
        repair_only.unwrap_or(false),
        None,
    )
    .await
    .map(|(snapshot, _)| snapshot)
}

#[tauri::command]
pub async fn uninstall_tool(
    app: tauri::AppHandle,
    expected_revision: u32,
    runtime_id: String,
) -> Result<Snapshot, AppError> {
    start_tool_operation(
        &app,
        expected_revision,
        runtime_id,
        ToolOperationKind::Uninstall,
        false,
        None,
    )
    .await
    .map(|(snapshot, _)| snapshot)
}

/// 外部请求使用调用方的 UUID 重试。桌面请求在提交时分配自己的操作号。
pub(crate) async fn start_tool_operation(
    app: &tauri::AppHandle,
    expected_revision: u32,
    runtime_id: String,
    kind: ToolOperationKind,
    repair_only: bool,
    request_id: Option<Uuid>,
) -> Result<(Snapshot, ToolOperation), AppError> {
    let state = app.state::<ApplicationState>();
    let tools = app.state::<ToolState>().inner().clone();
    let app = app.clone();
    let operation = ToolOperation::queued(
        request_id.unwrap_or_else(Uuid::new_v4).to_string(),
        runtime_id,
        kind,
    );
    with_store(&state, move |store| {
        if request_id.is_some() {
            store.require_external_collaboration()?;
        }
        let snapshot = store.snapshot()?;
        if let Some(record) = snapshot
            .tool_operations
            .iter()
            .find(|old| old.id == operation.id)
        {
            if record.runtime_id == operation.runtime_id && record.kind == operation.kind {
                let record = record.clone();
                return Ok((snapshot, record));
            }
            return Err(AppError::new(
                "request_conflict",
                "同一请求号已用于其他工具操作。",
            ));
        }
        if !installer::supported(&operation.runtime_id) {
            return Err(AppError::new(
                "install_unsupported",
                "尚未核实该工具的自动安装源，请查看官方安装方法。",
            ));
        }
        let previous = snapshot
            .installations
            .into_iter()
            .find(|i| i.runtime_id == operation.runtime_id);
        if kind == ToolOperationKind::Uninstall && previous.is_none() {
            return Err(AppError::new(
                "uninstall_unmanaged",
                "该工具由系统或其他安装器管理，无法在此卸载。",
            ));
        }
        let mut jobs = tools
            .jobs
            .lock()
            .map_err(|_| AppError::new("state", "安装服务暂不可用。"))?;
        if jobs.contains_key(&operation.runtime_id) {
            return Err(AppError::new(
                "tool_busy",
                "此工具已有安装、更新或卸载操作。",
            ));
        }
        let snapshot = store.apply(Mutation {
            expected_revision,
            command: Command::RecordToolOperation {
                operation: operation.clone(),
            },
        })?;
        let _ = app.emit("state-committed", snapshot.revision);
        // 提交操作和派发工作在同一闭包内完成，客户端断开也能按操作号找回任务。
        launch_tool_operation(
            &app,
            &tools,
            &mut jobs,
            operation.clone(),
            previous,
            repair_only,
        );
        Ok((snapshot, operation))
    })
    .await
}

fn launch_tool_operation(
    app: &tauri::AppHandle,
    tools: &ToolState,
    jobs: &mut HashMap<String, ToolJob>,
    operation: ToolOperation,
    previous: Option<ToolInstallation>,
    repair_only: bool,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    jobs.insert(
        operation.runtime_id.clone(),
        ToolJob {
            id: operation.id.clone(),
            cancel: (operation.kind == Some(ToolOperationKind::Install))
                .then(|| Arc::clone(&cancel)),
        },
    );
    let shared = Arc::clone(&app.state::<ApplicationState>().0);
    let app = app.clone();
    let tools = tools.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_tool_operation(app, shared, tools, operation, previous, repair_only, cancel)
    });
}

fn run_tool_operation(
    app: tauri::AppHandle,
    shared: Arc<Mutex<Result<Store, AppError>>>,
    tools: ToolState,
    operation: ToolOperation,
    previous: Option<ToolInstallation>,
    repair_only: bool,
    cancel: Arc<AtomicBool>,
) {
    let runtime_id = operation.runtime_id.clone();
    let id = operation.id.clone();
    let uninstall = operation.kind == Some(ToolOperationKind::Uninstall);
    let progress = |phase: &str, message: &str| {
        let mut update = operation.clone();
        update.phase = phase.into();
        update.message = message.into();
        if commit(&shared, &app, |store| record_tool_operation(store, update)).is_err() {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    let result = if uninstall {
        previous
            .ok_or_else(|| AppError::new("installation_missing", "安装记录已变化，请重新检测。"))
            .and_then(|installation| tool_lifecycle::uninstall(&tools.directory, &installation))
            .map(|()| ToolOutcome::Removed)
    } else {
        installer::install_or_repair(
            &runtime_id,
            &tools.directory,
            Arc::clone(&cancel),
            previous,
            repair_only,
            progress,
        )
    };
    // 安装器结束后进入提交阶段，取消请求此时只能读取结果。
    if let Ok(mut jobs) = tools.jobs.lock()
        && let Some(job) = jobs.get_mut(&runtime_id)
        && job.id == id
    {
        job.cancel = None;
    }
    if let Err(error) = result.and_then(|installation| {
        commit(&shared, &app, |store| {
            store.finish_tool_operation(&operation.id, installation)
        })
    }) {
        let mut failed = operation;
        failed.finished = true;
        failed.phase = if error.code == "cancelled" {
            "cancelled"
        } else {
            "failed"
        }
        .into();
        failed.error_code = Some(error.code);
        failed.message = error.message;
        let _ = commit(&shared, &app, |store| record_tool_operation(store, failed));
    }
    if let Ok(mut jobs) = tools.jobs.lock()
        && jobs.get(&runtime_id).is_some_and(|job| job.id == id)
    {
        jobs.remove(&runtime_id);
    }
}

#[tauri::command]
pub fn cancel_tool_install(
    tools: State<'_, ToolState>,
    runtime_id: String,
    operation_id: Option<String>,
) -> Result<(), AppError> {
    tools
        .cancel_install(&runtime_id, operation_id.as_deref())
        .map(|_| ())
}
