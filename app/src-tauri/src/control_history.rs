use crate::commands::{ApplicationState, read_store};
use hanaloom_core::{
    AppError,
    control_history::{ControlHistoryPage, ControlOutcome},
};
use tauri::{AppHandle, Emitter, Manager, State};

pub(crate) fn notify(app: &AppHandle, session: &str) {
    let _ = app.emit_to("main", "control-history-changed", session);
}

pub(crate) fn settle<T>(
    app: &AppHandle,
    session: &str,
    sequence: u32,
    result: Result<T, AppError>,
    dispatched: bool,
    applied: bool,
) -> Result<T, AppError> {
    let outcome = if applied || result.is_ok() {
        ControlOutcome::Completed
    } else if dispatched {
        ControlOutcome::Unconfirmed
    } else {
        ControlOutcome::Rejected
    };
    let state = app.state::<ApplicationState>();
    let saved = (|| {
        let store = state
            .0
            .lock()
            .map_err(|_| AppError::new("state", "状态服务暂不可用，请重启应用。"))?;
        store
            .as_ref()
            .map_err(Clone::clone)?
            .finish_external_control(sequence, outcome)
    })();
    notify(app, session);
    saved.map_err(|_| {
        AppError::new(
            "control_receipt",
            "未能保存操作结果，请核对原目标和操控记录。",
        )
    })?;
    result
}

#[tauri::command]
pub async fn control_history(
    state: State<'_, ApplicationState>,
    session_id: String,
    before: Option<u32>,
) -> Result<ControlHistoryPage, AppError> {
    read_store(&state, move |store| {
        store.control_history(&session_id, before)
    })
    .await
}
