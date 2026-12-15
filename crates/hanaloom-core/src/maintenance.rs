use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Copy, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum RunCacheAction {
    Inspect,
    Clean,
}

#[derive(Default, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunCacheResult {
    #[ts(type = "number")]
    pub bytes: u64,
    pub profiles: u32,
    pub retained: u32,
    #[ts(type = "number")]
    pub removed_bytes: u64,
    pub removed: u32,
    pub errors: u32,
}

#[derive(Clone, Copy, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum VoicePackAction {
    Inspect,
    Download,
    Cancel,
    Remove,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum VoicePackStatus {
    Checking,
    Missing,
    Downloading,
    Installing,
    Cancelling,
    Ready,
    Removing,
    Failed,
}

#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VoicePackSnapshot {
    pub revision: u32,
    pub status: VoicePackStatus,
    pub received: u32,
    pub total: u32,
    pub error: Option<crate::AppError>,
}

/// 听写内容只经当前输入框持有的通道返回，不写入共享快照或运行历史。
#[derive(Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum DictationEvent {
    Listening { level: f32, text: Option<String> },
    Finished { text: Option<String> },
    Failed { error: crate::AppError },
}
