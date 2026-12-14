use crate::commands::{ApplicationState, with_store};
use hanabi_core::{AppError, ExternalMcpAccess};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tauri::{Emitter, Manager, State};

#[cfg(windows)]
mod agent_tools;
#[cfg(windows)]
mod bridge;
#[cfg(windows)]
mod connections;
#[cfg(windows)]
mod extensions;
#[cfg(windows)]
mod model_services;
#[cfg(windows)]
mod operations;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
pub use bridge::bridge_main;

pub const BACKGROUND_ARG: &str = "--mcp-background";

#[cfg(windows)]
fn local_database(config: &tauri::utils::config::Config) -> Option<std::path::PathBuf> {
    dirs::data_local_dir().map(|root| {
        root.join(&config.identifier)
            .join(hanabi_core::DATABASE_NAME)
    })
}

#[cfg(windows)]
pub fn check_background_start(config: &tauri::utils::config::Config) -> Result<(), AppError> {
    let database = local_database(config)
        .ok_or_else(|| AppError::new("mcp_unavailable", "无法定位 Windows 应用数据目录。"))?;
    hanabi_core::Store::check_external_mcp_start(&database, false)
}

pub struct Endpoint(bool);

#[derive(Default)]
struct NavigationProtection {
    chat: AtomicBool,
    unsaved: AtomicBool,
}

pub fn attach(app: &tauri::AppHandle) -> bool {
    app.manage(Arc::new(NavigationProtection::default()));
    #[cfg(windows)]
    let endpoint = pipe::listen(app.clone()).is_ok();
    #[cfg(not(windows))]
    let endpoint = false;
    app.manage(Endpoint(endpoint));
    endpoint
}

#[tauri::command]
pub fn protect_navigation(app: tauri::AppHandle, chat: bool, unsaved: bool) {
    let current = app.state::<Arc<NavigationProtection>>();
    current.chat.store(chat, Ordering::Release);
    current.unsaved.store(unsaved, Ordering::Release);
}

#[cfg(windows)]
pub(crate) fn has_uncommitted_input(app: &tauri::AppHandle) -> bool {
    app.state::<Arc<NavigationProtection>>()
        .unsaved
        .load(Ordering::Acquire)
}

#[tauri::command]
pub async fn external_mcp_settings(
    state: State<'_, ApplicationState>,
) -> Result<ExternalMcpAccess, AppError> {
    with_store(&state, |store| store.external_mcp_access()).await
}

#[tauri::command]
pub async fn set_external_mcp_access(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    access: ExternalMcpAccess,
) -> Result<(), AppError> {
    #[cfg(windows)]
    let runtime = app.clone();
    with_store(&state, move |store| {
        store.set_external_mcp_access(access)?;
        #[cfg(windows)]
        if access != ExternalMcpAccess::Collaborate {
            runtime
                .state::<crate::desktop::DesktopControl>()
                .release_external();
            runtime
                .state::<crate::browser::BrowserControl>()
                .release_external();
        }
        Ok(())
    })
    .await?;
    let _ = app.emit("external-mcp-settings-changed", access);
    Ok(())
}

#[tauri::command]
pub fn external_mcp_config(app: tauri::AppHandle) -> Result<Value, AppError> {
    if !app.state::<Endpoint>().0 {
        return Err(AppError::new(
            "mcp_unavailable",
            "本机 MCP 入口暂不可用，请检查 Windows 主窗口。",
        ));
    }
    let exe = std::env::current_exe()
        .map_err(|_| AppError::new("mcp_unavailable", "无法定位本机 MCP 程序。"))?;
    Ok(json!({"mcpServers":{"hanabi":{"command":exe,"args":["--mcp"]}}}))
}
