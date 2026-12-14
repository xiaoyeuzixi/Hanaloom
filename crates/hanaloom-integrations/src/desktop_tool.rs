use hanaloom_core::{AppError, ChatImageData, ChatRun, desktop::DesktopAction};
use serde_json::Value;
use std::{future::Future, pin::Pin};

#[cfg(windows)]
pub mod windows_mcp;

pub struct DesktopReply {
    pub data: Value,
    pub image: Option<ChatImageData>,
}

pub fn supports_visual_observation(run: &ChatRun) -> bool {
    hanaloom_core::supports_chat_images(&run.member.runtime.0)
        && run
            .resolved_model
            .as_ref()
            .and_then(|model| model.preset.as_ref())
            .and_then(|preset| preset.image_input)
            == Some(true)
}

pub trait DesktopHost: Send + Sync {
    fn lease(&self, session: &str) -> Option<String>;
    fn act(
        &self,
        session: String,
        lease: String,
        run: ChatRun,
        action: DesktopAction,
    ) -> Pin<Box<dyn Future<Output = Result<DesktopReply, AppError>> + Send + '_>>;
    fn validate_frame(
        &self,
        session: &str,
        lease: &str,
        run: &ChatRun,
        observation: &str,
    ) -> Result<(), AppError>;
    fn release_run(&self, session: &str, lease: &str, run: &str);
}
