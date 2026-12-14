use crate::{
    commands::{ApplicationState, with_store},
    file_export::{Format, save_text},
};
use hanaloom_core::{
    AppError,
    maintenance::{RunCacheAction, RunCacheResult},
};
use hanaloom_integrations::diagnostics::{DiagnosticEvent, DiagnosticReport, Diagnostics};
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

#[tauri::command]
pub async fn run_cache(
    app: tauri::AppHandle,
    action: RunCacheAction,
) -> Result<RunCacheResult, AppError> {
    operate(&app, action, false).await
}

pub(crate) async fn operate(
    app: &tauri::AppHandle,
    action: RunCacheAction,
    external: bool,
) -> Result<RunCacheResult, AppError> {
    let state: State<'_, ApplicationState> = app.state();
    let shared = state.0.clone();
    let app = app.clone();
    let data = app
        .path()
        .app_local_data_dir()
        .map_err(|_| AppError::new("run_cache", "无法定位临时缓存所在的应用目录。"))?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = hanaloom_integrations::run_cache::manage(&data, action, || {
            let guard = shared
                .lock()
                .map_err(|_| AppError::new("state", "状态服务暂不可用，请重启应用。"))?;
            let store = guard.as_ref().map_err(Clone::clone)?;
            if external {
                match action {
                    RunCacheAction::Inspect => store.require_external_access()?,
                    RunCacheAction::Clean => store.require_external_collaboration()?,
                }
            }
            let snapshot = store.snapshot()?;
            Ok(snapshot
                .projects
                .into_iter()
                .chain(snapshot.archived_projects)
                .map(|project| project.path.into())
                .collect())
        })?;
        if matches!(action, RunCacheAction::Clean) {
            let _ = app.emit("run-cache-changed", &result);
            app.state::<Arc<Diagnostics>>()
                .record(DiagnosticEvent::CacheCleaned {
                    removed: result.removed,
                    errors: result.errors,
                });
        }
        Ok(result)
    })
    .await
    .map_err(|_| AppError::new("worker", "缓存维护未完成，请重试。"))?
}

pub(crate) async fn diagnostics_report(
    app: &tauri::AppHandle,
    external: bool,
) -> Result<DiagnosticReport, AppError> {
    let state = app.state::<ApplicationState>();
    if external {
        with_store(&state, |store| store.require_external_access()).await?;
    }
    let log = Arc::clone(app.state::<Arc<Diagnostics>>().inner());
    let version = app.package_info().version.to_string();
    let report = tauri::async_runtime::spawn_blocking(move || {
        log.report(version).map_err(|_| {
            AppError::new("diagnostics_read", "无法读取本机诊断，请检查应用数据目录。")
        })
    })
    .await
    .map_err(|_| AppError::new("worker", "生成诊断未完成，请重试。"))??;
    if external {
        with_store(&state, |store| store.require_external_access()).await?;
    }
    Ok(report)
}

#[tauri::command]
pub async fn save_diagnostics(window: tauri::WebviewWindow) -> Result<Option<String>, AppError> {
    let report = diagnostics_report(window.app_handle(), false).await?;
    let mut body = serde_json::to_string_pretty(&report)
        .map_err(|_| AppError::new("diagnostics_format", "无法生成诊断文件。"))?;
    body.push('\n');
    let (title, name) = if crate::appearance::window_english(&window).await {
        ("Save diagnostics", "Hanaloom-diagnostics.json")
    } else {
        ("保存运行诊断", "Hanaloom-运行诊断.json")
    };
    save_text(window, title, name.into(), body, None, Format::Json).await
}
