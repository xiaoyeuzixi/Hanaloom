use crate::AppError;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::time::SystemTime;
use ts_rs::TS;
use url::Url;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum BrowserKind {
    #[default]
    Builtin,
    Edge,
    Chrome,
}

impl BrowserKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Builtin => "内置浏览器",
            Self::Edge => "Microsoft Edge",
            Self::Chrome => "Google Chrome",
        }
    }
}

pub fn task_address(value: &str) -> Option<Url> {
    if value.len() > 8192 {
        return None;
    }
    let url = Url::parse(value.trim()).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && !matches!(
            url.host_str()?.trim_end_matches('.'),
            "tauri.localhost" | "ipc.localhost"
        )
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

pub struct AssignedPage {
    pub number: u32,
    pub kind: BrowserKind,
    pub url: String,
    pub interact: bool,
    pub instructions: String,
}

pub fn retry_seconds(until: u64) -> u64 {
    let now = SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_millis() as u64;
    until.saturating_sub(now).div_ceil(1000)
}

pub(crate) fn require_retry_ready(db: &Connection, run: &str) -> Result<(), AppError> {
    let until: Option<i64> = db
        .query_row(
            "SELECT payload->>'$.browserRetryAtMs' FROM chat_runs WHERE id=?1",
            [run],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let seconds = until
        .and_then(|ms| u64::try_from(ms).ok())
        .map_or(0, retry_seconds);
    if seconds > 0 {
        return Err(AppError::new(
            "browser_retry_wait",
            &format!("站点要求继续等待约 {seconds} 秒，之后可在原会话重试。"),
        ));
    }
    Ok(())
}

#[derive(Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum BrowserCommand {
    State,
    Open { url: String },
    NewTab,
    SelectTab { id: String },
    CloseTab { id: String },
    Back,
    Forward,
    Reload,
    Close,
    GiveControl,
    TakeControl,
}

#[derive(Clone, Serialize, TS)]
pub struct BrowserTab {
    pub id: String,
    pub title: String,
    pub url: String,
}

#[derive(Clone, Default, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BrowserPage {
    pub target_id: String,
    pub tabs: Vec<BrowserTab>,
    pub url: String,
    pub title: String,
    pub can_back: bool,
    pub can_forward: bool,
    pub agent_enabled: bool,
    pub member: Option<String>,
}

#[derive(Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum BrowserControlCommand {
    State,
    GiveControl,
    TakeControl,
    Stop,
    StopTaskPage {
        #[serde(rename = "runId")]
        run_id: String,
    },
}

#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TaskBrowserTarget {
    pub run_id: String,
    pub number: u32,
    pub member: String,
    pub kind: BrowserKind,
    pub title: String,
    pub url: String,
    pub connecting: bool,
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTarget {
    pub id: String,
    pub kind: BrowserKind,
    pub title: String,
    pub connected: bool,
    pub connecting: bool,
    pub revision: Option<String>,
    pub member: Option<String>,
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BrowserControlState {
    pub session_id: String,
    pub target: Option<BrowserTarget>,
    pub task_pages: Vec<TaskBrowserTarget>,
}

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum PageAction {
    Open {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<BrowserKind>,
    },
    Observe {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<u32>,
    },
    Click {
        observation: String,
        element: u16,
    },
    Select {
        observation: String,
        element: u16,
        value: String,
    },
    Scroll {
        observation: String,
        down: bool,
    },
}

impl PageAction {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Open { .. } => "打开网页",
            Self::Observe { .. } => "读取网页",
            Self::Click { .. } => "点击网页控件",
            Self::Select { .. } => "选择网页选项",
            Self::Scroll { .. } => "滚动网页",
        }
    }
}

#[derive(Clone, Copy, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct BrowserBounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
