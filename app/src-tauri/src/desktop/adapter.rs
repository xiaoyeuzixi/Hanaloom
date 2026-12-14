use super::{error, native::Binding};
use hanaloom_core::{AppError, desktop::DesktopAction};
use hanaloom_integrations::desktop_tool::windows_mcp;
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn check_dialog(target: &Binding) -> Result<(), AppError> {
    if target.has_owned_dialog() {
        Err(AppError::new(
            "desktop_dialog",
            "请在原窗口处理对话框，再交给 Agent。",
        ))
    } else {
        Ok(())
    }
}

pub(super) fn perform(
    directory: &Path,
    target: &Binding,
    key: Option<&Value>,
    action: &DesktopAction,
    authorize: impl Fn(&dyn Fn() -> Result<(), AppError>) -> Result<(), AppError>,
    apply: impl Fn(&dyn Fn() -> Result<(), AppError>) -> Result<(), AppError>,
) -> Result<(Value, Vec<Value>), AppError> {
    let mut request = serde_json::to_value(action).map_err(|_| error("窗口操作参数无效。"))?;
    request["id"] = json!(1);
    request["binding"] = target.worker_identity();
    if let Some(key) = key {
        request["elementKey"] = key.clone();
    }
    let mut reply = windows_mcp::execute(
        directory,
        request,
        |send| {
            check_dialog(target)?;
            authorize(send)
        },
        |send| {
            check_dialog(target)?;
            apply(send)
        },
    )?;
    if reply["ok"] != true {
        let message = reply["message"].as_str().unwrap_or("无法读取窗口控件。");
        return Err(AppError::new(
            if reply["code"] == "desktop_dialog" {
                "desktop_dialog"
            } else {
                "desktop_control"
            },
            message,
        ));
    }
    let keys = if let Some(keys) = reply
        .as_object_mut()
        .and_then(|reply| reply.remove("elementKeys"))
    {
        serde_json::from_value(keys).map_err(|_| error("控件回执无效，请重新观察。"))?
    } else {
        Vec::new()
    };
    reply
        .as_object_mut()
        .ok_or_else(|| error("窗口回执无效。"))?
        .remove("id");
    reply["window"] = json!(target.window.title);
    Ok((reply, keys))
}
