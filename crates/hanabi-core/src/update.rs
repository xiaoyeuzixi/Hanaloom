use crate::AppError;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Serialize, Deserialize, TS)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AppUpdateAction {
    Inspect,
    Check,
    SetAutomatic { enabled: bool },
    RemindLater { operation_id: String },
    Download { operation_id: String },
    Cancel { operation_id: String },
    RequestInstall { operation_id: String },
    Install { operation_id: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AppUpdateStatus {
    Closed,
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Ready,
    Installing,
    Failed,
}

#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateSnapshot {
    pub version: String,
    pub release_page: String,
    pub status: AppUpdateStatus,
    pub automatic: bool,
    pub checked_at: Option<u32>,
    pub operation_id: Option<String>,
    pub update_version: Option<String>,
    pub notes: Option<String>,
    pub received: u32,
    pub total: Option<u32>,
    pub notify: bool,
    pub install_requested: bool,
    pub installed_version: Option<String>,
    pub error: Option<AppError>,
    /// UI 只消费更晚的状态，避免进度消息与 IPC 回执到达顺序不同。
    pub sequence: u32,
}
