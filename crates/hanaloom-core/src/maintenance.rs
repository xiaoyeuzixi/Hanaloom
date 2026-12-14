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
