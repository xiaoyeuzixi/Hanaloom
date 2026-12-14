//! 外来网页使用独立的原生子视图，只有主界面持有 Tauri IPC。
use hanaloom_core::{
    AppError,
    browser::{BrowserBounds, BrowserCommand, BrowserKind, BrowserPage, BrowserTab, BrowserTarget},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};
use tauri::{Emitter, Manager};
use wry::{WebView, WebViewBuilder};
pub(crate) mod commands;
mod control;
mod external;
mod runtime;
mod task_pages;
pub use control::BrowserControl;

struct Page {
    id: String,
    view: WebView,
    title: Rc<RefCell<String>>,
    loading: Rc<Cell<bool>>,
}
impl Page {
    fn target(&self) -> BrowserTarget {
        BrowserTarget {
            id: self.id.clone(),
            kind: BrowserKind::Builtin,
            title: self.title.borrow().clone(),
            connected: self
                .view
                .url()
                .ok()
                .and_then(|url| web_address(&url))
                .is_some(),
            connecting: false,
            revision: None,
            member: None,
        }
    }
}
#[derive(Default)]
struct Tabs {
    pages: Vec<Page>,
    active: usize,
}
impl Tabs {
    fn active(&self) -> Option<&Page> {
        self.pages.get(self.active)
    }

    fn select(&mut self, index: usize, session: &str) -> Result<(), AppError> {
        if self.active != index
            && let Some(previous) = self.active()
        {
            previous
                .view
                .set_visible(false)
                .map_err(|_| error("无法隐藏上一标签页。"))?;
        }
        self.active = index;
        if let Some(page) = self.active() {
            position(session, page)?;
        }
        Ok(())
    }
}
#[derive(Default)]
struct Layout {
    sequence: u64,
    target: Option<(String, BrowserBounds)>,
}
thread_local! {
    static PAGES: RefCell<HashMap<String, Tabs>> = RefCell::default();
    static LAYOUT: RefCell<Layout> = RefCell::default();
    static BUILDING: Cell<bool> = const { Cell::new(false) };
}
fn error(message: &str) -> AppError {
    AppError::new("browser", message)
}

fn web_address(raw: &str) -> Option<tauri::Url> {
    let url = tauri::Url::parse(raw).ok()?;
    let host = url.host_str()?.trim_end_matches('.');
    (matches!(url.scheme(), "http" | "https")
        && !matches!(host, "tauri.localhost" | "ipc.localhost")
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

async fn on_ui<T: Send + 'static>(
    app: &tauri::AppHandle,
    work: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        if !tx.is_closed() {
            let _ = tx.send(work());
        }
    })
    .map_err(|_| error("浏览器窗口已关闭。"))?;
    rx.await.map_err(|_| error("浏览器操作已中断。"))?
}

fn position(session: &str, page: &Page) -> Result<(), AppError> {
    let bounds = LAYOUT.with_borrow(|layout| {
        layout
            .target
            .as_ref()
            .filter(|(id, _)| id == session)
            .map(|(_, b)| *b)
    });
    if let Some(b) = bounds {
        page.view
            .set_bounds(wry::Rect {
                position: wry::dpi::PhysicalPosition::new(b.x as i32, b.y as i32).into(),
                size: wry::dpi::PhysicalSize::new(b.width, b.height).into(),
            })
            .map_err(|_| error("无法调整网页区域。"))?;
    }
    page.view
        .set_visible(bounds.is_some())
        .map_err(|_| error("无法切换网页可见状态。"))
}

#[tauri::command]
pub async fn browser_layout(
    window: tauri::WebviewWindow,
    session_id: String,
    sequence: u64,
    bounds: Option<BrowserBounds>,
) -> Result<(), AppError> {
    let handle = window.app_handle().clone();
    on_ui(&handle, move || {
        if !window.state::<BrowserControl>().builtin_enabled() {
            return Ok(());
        }
        let size = window
            .inner_size()
            .map_err(|_| error("无法读取窗口尺寸。"))?;
        let bounds = bounds.filter(|b| {
            b.width > 0
                && b.height > 0
                && b.x.saturating_add(b.width) <= size.width + 2
                && b.y.saturating_add(b.height) <= size.height + 2
        });
        let newer = LAYOUT.with_borrow_mut(|layout| {
            if sequence <= layout.sequence {
                return false;
            }
            layout.sequence = sequence;
            layout.target = bounds.map(|b| (session_id, b));
            true
        });
        if newer {
            PAGES.with_borrow(|pages| {
                pages
                    .iter()
                    .filter_map(|(id, tabs)| Some((id, tabs.active()?)))
                    .try_for_each(|(id, p)| position(id, p))
            })?;
        }
        Ok(())
    })
    .await
}

fn current(
    tabs: &Tabs,
    control: &BrowserControl,
    session: &str,
) -> Result<Option<BrowserPage>, AppError> {
    let Some(page) = tabs.active() else {
        return Ok(None);
    };
    let target = control.bind_state(session, page.target());
    Ok(Some(BrowserPage {
        target_id: page.id.clone(),
        tabs: tabs
            .pages
            .iter()
            .map(|p| BrowserTab {
                id: p.id.clone(),
                title: p.title.borrow().clone(),
                url: p.view.url().unwrap_or_default(),
            })
            .collect(),
        url: page.view.url().map_err(|_| error("无法读取网页地址。"))?,
        title: page.title.borrow().clone(),
        can_back: page.view.can_go_back().unwrap_or(false),
        can_forward: page.view.can_go_forward().unwrap_or(false),
        agent_enabled: target.revision.is_some(),
        member: target.member,
    }))
}

fn new_page(
    window: &tauri::WebviewWindow,
    session: &str,
    url: Option<&tauri::Url>,
) -> Result<Page, AppError> {
    let directory = window
        .app_handle()
        .path()
        .app_local_data_dir()
        .map_err(|_| error("无法读取浏览器数据目录。"))?
        .join("browser-profile");
    let mut profile = wry::WebContext::new(Some(directory));
    let notify = window.app_handle().clone();
    let target = session.to_owned();
    let changed = move || {
        let _ = notify.emit_to("main", "browser-page-changed", &target);
    };
    let loaded = changed.clone();
    let title = Rc::new(RefCell::new(String::new()));
    let caption = Rc::clone(&title);
    let loading = Rc::new(Cell::new(true));
    let pending = Rc::clone(&loading);
    let id = uuid::Uuid::new_v4().to_string();
    let opener_id = id.clone();
    let opener_window = window.clone();
    let opener_session = session.to_owned();
    let view = WebViewBuilder::new_with_web_context(&mut profile)
        .with_url(url.map_or("about:blank", tauri::Url::as_str))
        .with_visible(false)
        .with_focused(false)
        .with_devtools(false)
        .with_clipboard(false)
        .with_general_autofill_enabled(false)
        .with_navigation_handler(|s| web_address(&s).is_some())
        .with_new_window_req_handler(move |raw, _| {
            if let Some(url) = web_address(&raw) {
                let window = opener_window.clone();
                let sid = opener_session.clone();
                let origin = opener_id.clone();
                // WebView2 的弹窗回调先退出，再创建同一会话的子视图，避免原生消息循环重入。
                tauri::async_runtime::spawn(async move {
                    if let Err(e) =
                        commands::open_link(window.clone(), sid.clone(), origin, url).await
                    {
                        let _ = window.emit_to("main", "browser-link-error", (sid, e.message));
                    }
                });
            }
            wry::NewWindowResponse::Deny
        })
        .with_download_started_handler(|_, _| false)
        .with_permission_handler(|_| wry::PermissionResponse::Deny)
        .with_on_page_load_handler(move |event, _| {
            pending.set(matches!(event, wry::PageLoadEvent::Started));
            loaded();
        })
        .with_document_title_changed_handler(move |value| {
            *caption.borrow_mut() = value;
            changed();
        })
        .build_as_child(window)
        .map_err(|_| error("无法建立内置网页，请检查 WebView2 Runtime。"))?;
    Ok(Page {
        id,
        view,
        title,
        loading,
    })
}

fn add_tab(
    window: &tauri::WebviewWindow,
    session: &str,
    url: Option<&tauri::Url>,
) -> Result<(), AppError> {
    if BUILDING.replace(true) {
        return Err(error("浏览器正在打开网页，请稍后重试。"));
    }
    let result = new_page(window, session, url);
    BUILDING.set(false);
    let page = result?;
    PAGES.with_borrow_mut(|sessions| {
        let tabs = sessions.entry(session.to_owned()).or_default();
        let index = tabs.pages.len();
        tabs.pages.push(page);
        tabs.select(index, session)
    })
}

async fn builtin(
    window: tauri::WebviewWindow,
    session_id: String,
    action: BrowserCommand,
) -> Result<Option<BrowserPage>, AppError> {
    let handle = window.app_handle().clone();
    let control = handle.state::<BrowserControl>().inner().clone();
    on_ui(&handle, move || {
        if !control.builtin_enabled() {
            return Err(error("内置浏览器已在设置中关闭。"));
        }
        let url = match &action {
            BrowserCommand::Open { url } => Some(
                web_address(url).ok_or_else(|| error("请输入有效的 HTTP 或 HTTPS 网页地址。"))?,
            ),
            _ => None,
        };
        let empty = PAGES.with_borrow(|sessions| !sessions.contains_key(&session_id));
        let create = matches!(action, BrowserCommand::NewTab) || (empty && url.is_some());
        if create {
            PAGES.with_borrow(|sessions| {
                if let Some(page) = sessions.get(&session_id).and_then(Tabs::active) {
                    control.revoke_target(&session_id, &page.id);
                }
            });
            add_tab(&window, &session_id, url.as_ref())?;
        }
        let changed = !matches!(action, BrowserCommand::State);
        let state = PAGES.with_borrow_mut(|sessions| {
            let Some(tabs) = sessions.get_mut(&session_id) else {
                return Ok(None);
            };
            if !create {
                let active = tabs.active;
                match action {
                    BrowserCommand::State => (),
                    BrowserCommand::SelectTab { id } => {
                        let index = tabs
                            .pages
                            .iter()
                            .position(|p| p.id == id)
                            .ok_or_else(|| error("该标签页已关闭。"))?;
                        if index != active {
                            control.revoke_target(&session_id, &tabs.pages[active].id);
                            tabs.select(index, &session_id)?;
                        }
                    }
                    BrowserCommand::Close | BrowserCommand::CloseTab { .. } => {
                        let index = if let BrowserCommand::CloseTab { id } = action {
                            tabs.pages
                                .iter()
                                .position(|p| p.id == id)
                                .ok_or_else(|| error("该标签页已关闭。"))?
                        } else {
                            active
                        };
                        if index == active {
                            control.revoke_target(&session_id, &tabs.pages[active].id);
                        }
                        tabs.pages.remove(index);
                        if tabs.pages.is_empty() {
                            sessions.remove(&session_id);
                            return Ok(None);
                        }
                        tabs.active = if index < active {
                            active - 1
                        } else {
                            active.min(tabs.pages.len() - 1)
                        };
                        position(&session_id, &tabs.pages[tabs.active])?;
                    }
                    BrowserCommand::GiveControl => {
                        let target = tabs.pages[active].target();
                        if !target.connected {
                            return Err(error("先在当前会话打开网页。"));
                        }
                        control.require_agent_enabled()?;
                        control.revoke(&session_id, None, true)?;
                        control.handoff(&session_id, &target.id)?;
                    }
                    BrowserCommand::TakeControl => {
                        control.revoke_target(&session_id, &tabs.pages[active].id);
                    }
                    BrowserCommand::NewTab => (),
                    navigation => {
                        let page = &tabs.pages[active];
                        control.revoke_target(&session_id, &page.id);
                        let result = match navigation {
                            BrowserCommand::Open { url } => {
                                page.loading.set(true);
                                page.view.load_url(&url)
                            }
                            BrowserCommand::Reload => page.view.reload(),
                            BrowserCommand::Back => page.view.go_back(),
                            BrowserCommand::Forward => page.view.go_forward(),
                            _ => unreachable!(),
                        };
                        if result.is_err() {
                            page.loading.set(false);
                        }
                        result.map_err(|_| error("网页导航失败，请检查连接后重试。"))?;
                    }
                }
            }
            current(tabs, &control, &session_id)
        })?;
        if changed {
            control.notify(&session_id);
        }
        Ok(state)
    })
    .await
}
