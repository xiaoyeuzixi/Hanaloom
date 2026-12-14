use hanaloom_core::AppError;
use std::{io::Write, path::PathBuf};
use tauri_plugin_dialog::DialogExt;

pub(crate) enum Format {
    Markdown,
    Json,
}

pub(crate) async fn save_text(
    window: tauri::WebviewWindow,
    title: &'static str,
    name: String,
    body: String,
    directory: Option<PathBuf>,
    format: Format,
) -> Result<Option<String>, AppError> {
    // 内容先生成快照。等待文件选择期间不占用数据库锁。
    tauri::async_runtime::spawn_blocking(move || {
        let (description, extension) = match format {
            Format::Markdown => ("Markdown", "md"),
            Format::Json => ("JSON", "json"),
        };
        let mut dialog = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title(title)
            .set_file_name(name)
            .add_filter(description, &[extension]);
        if let Some(directory) = directory.filter(|path| path.is_dir()) {
            dialog = dialog.set_directory(directory);
        }
        let Some(file) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let path = file.into_path().map_err(|_| {
            AppError::new("export_path", &format!("请选择本机 {description} 文件。"))
        })?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        {
            return Err(AppError::new(
                "export_type",
                &format!("请使用 .{extension} 扩展名保存文档。"),
            ));
        }
        let parent = path
            .parent()
            .ok_or_else(|| AppError::new("export_path", "请选择保存文件夹。"))?;
        let write_error = |_| {
            AppError::new(
                "export_write",
                &format!("未能写入 {description} 文件，请检查保存位置和写入权限。"),
            )
        };
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(write_error)?;
        file.write_all(body.as_bytes()).map_err(write_error)?;
        file.as_file().sync_all().map_err(write_error)?;
        file.persist(&path)
            .map_err(|error| write_error(error.error))?;
        Ok(Some(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        ))
    })
    .await
    .map_err(|_| AppError::new("export_worker", "导出未完成，请重试。"))?
}
