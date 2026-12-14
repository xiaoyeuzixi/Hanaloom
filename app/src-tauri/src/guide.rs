use crate::commands::{ApplicationState, with_store};
use hanabi_core::{AppError, Theme};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub(crate) const LABEL: &str = "guide";
static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn unavailable() -> AppError {
    AppError::new("guide_window", "无法打开使用指南，请稍后重试。")
}

#[tauri::command]
pub async fn guide_appearance(app: AppHandle) -> Theme {
    with_store(&app.state::<ApplicationState>(), |store| {
        Ok(store.snapshot()?.theme)
    })
    .await
    .unwrap_or(Theme::Light)
}

#[tauri::command]
pub async fn open_usage_guide(app: AppHandle) -> Result<(), AppError> {
    let _opening = OPENING.lock().await;
    let window = if let Some(window) = app.get_webview_window(LABEL) {
        window
    } else {
        let theme = match guide_appearance(app.clone()).await {
            Theme::Light => tauri::Theme::Light,
            Theme::Dark => tauri::Theme::Dark,
        };
        // 窗口创建在异步命令中完成，避免 Windows WebView2 阻塞当前窗口的消息循环。
        WebviewWindowBuilder::new(&app, LABEL, WebviewUrl::App("index.html".into()))
            .title(format!("使用指南 · {}", app.package_info().name))
            .inner_size(760.0, 650.0)
            .min_inner_size(440.0, 420.0)
            .center()
            .theme(Some(theme))
            .browser_accelerator_keys(false)
            .build()
            .map_err(|_| unavailable())?
    };
    window.show().map_err(|_| unavailable())?;
    window.unminimize().map_err(|_| unavailable())?;
    window.set_focus().map_err(|_| unavailable())
}

#[tauri::command]
pub async fn start_guide_tour(app: AppHandle) -> Result<(), AppError> {
    crate::lifecycle::show_main(&app).map_err(|_| unavailable())?;
    app.emit_to("main", "guide-tour-requested", ())
        .map_err(|_| unavailable())
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum GuideAction {
    Inspect,
    Open,
    Close,
    Tour,
}

pub(crate) async fn external_guide(
    app: &AppHandle,
    action: GuideAction,
) -> Result<Value, AppError> {
    let inspect = matches!(action, GuideAction::Inspect);
    with_store(&app.state::<ApplicationState>(), move |store| {
        if inspect {
            store.require_external_access()
        } else {
            store.require_external_collaboration()
        }
    })
    .await?;
    match action {
        GuideAction::Inspect => (),
        GuideAction::Open => open_usage_guide(app.clone()).await?,
        GuideAction::Close => {
            let _opening = OPENING.lock().await;
            if let Some(window) = app.get_webview_window(LABEL) {
                window.destroy().map_err(|_| unavailable())?;
            }
        }
        GuideAction::Tour => start_guide_tour(app.clone()).await?,
    }
    Ok(json!({"guideOpen": app.get_webview_window(LABEL).is_some()}))
}
