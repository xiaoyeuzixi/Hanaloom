//! 由 Agent 显式选择网页工具。会话页按用户交出的控制标识校验，独立页按运行回收。
use hanaloom_core::{
    AppError, ChatRun,
    browser::{BrowserKind, PageAction},
};
use std::{future::Future, pin::Pin, sync::Mutex};

pub struct RequestedPage {
    pub target: BrowserKind,
    pub url: Option<String>,
}

pub struct BrowserLease(pub Mutex<Option<String>>);

/// 调试复用同一入口。仅显式请求保留证据时，才会向项目的 review 目录写图。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPreview {
    pub entry: String,
    /// 仅连接本机回环上的项目服务。浏览器在执行页面脚本前还要核对入口内容。
    pub local_port: Option<u16>,
    pub width: u32,
    pub height: u32,
    pub orbit: bool,
    pub save: bool,
    pub image: bool,
    pub steps: Vec<PreviewStep>,
}

/// 仅支持浏览器的真实控件操作，不能传入任意脚本或系统按键。
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum PreviewStep {
    Click {
        selector: String,
        #[serde(default)]
        confirm: bool,
    },
    Fill {
        selector: String,
        value: String,
    },
    Press {
        selector: String,
        key: String,
        #[serde(default)]
        confirm: bool,
    },
    Wait {
        ms: u32,
    },
}

pub trait BrowserHost: Send + Sync {
    /// 预览在独立窗口内完成，不占用用户正在浏览的标签页。
    fn preview_project<'a>(
        &'a self,
        root: &'a std::path::Path,
        preview: &'a ProjectPreview,
    ) -> Pin<Box<dyn Future<Output = Result<String, AppError>> + Send + 'a>>;
    fn lease(&self, session: &str) -> Option<String>;
    fn act<'a>(
        &'a self,
        session: &'a str,
        lease: &'a BrowserLease,
        run: &'a ChatRun,
        action: PageAction,
    ) -> Pin<Box<dyn Future<Output = Result<String, AppError>> + Send + 'a>>;
    fn release_run(&self, session: &str, lease: &BrowserLease, run: &str);
}
