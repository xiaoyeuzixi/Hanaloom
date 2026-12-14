use hanaloom_core::{AppError, ValidationSession};
use std::path::PathBuf;
use tauri::Manager;
use uuid::Uuid;

fn archive(app: &tauri::AppHandle) -> Result<PathBuf, AppError> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("validation"))
        .map_err(|_| AppError::new("report", "无法定位本机测试记录。"))
}

#[tauri::command]
pub async fn validation_report_available(app: tauri::AppHandle) -> Result<bool, AppError> {
    let path = archive(&app)?.join("index.html");
    tauri::async_runtime::spawn_blocking(move || path.is_file())
        .await
        .map_err(|_| AppError::new("worker", "检查本机测试记录失败。"))
}

#[tauri::command]
pub async fn validation_report(app: tauri::AppHandle) -> Result<(), AppError> {
    let path = archive(&app)?.join("index.html");
    tauri::async_runtime::spawn_blocking(move || {
        if !path.is_file() {
            return Err(AppError::new("report", "本机测试记录尚未生成。"));
        }
        tauri_plugin_opener::open_path(path, None::<&str>)
            .map_err(|_| AppError::new("report", "无法用浏览器打开本机测试记录。"))
    })
    .await
    .map_err(|_| AppError::new("worker", "打开报告失败。"))?
}

#[tauri::command]
pub async fn validation_sessions(
    app: tauri::AppHandle,
) -> Result<Option<Vec<ValidationSession>>, AppError> {
    let path = archive(&app)?.join("sessions.json");
    tauri::async_runtime::spawn_blocking(move || match std::fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)
            .map(Some)
            .map_err(|_| AppError::new("report", "本机测试索引格式有误，请重新生成。")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(AppError::new("report", "无法读取测试索引。")),
    })
    .await
    .map_err(|_| AppError::new("worker", "读取索引失败。"))?
}

#[tauri::command]
pub async fn validation_transcript(app: tauri::AppHandle, id: String) -> Result<String, AppError> {
    let id = Uuid::parse_str(&id).map_err(|_| AppError::new("report", "测试会话标识无效。"))?;
    let path = archive(&app)?.join("sessions").join(format!("{id}.txt"));
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::read_to_string(path)
            .map_err(|_| AppError::new("report", "未找到测试原文，请重新生成本机报告。"))
    })
    .await
    .map_err(|_| AppError::new("worker", "读取测试原文失败。"))?
}
