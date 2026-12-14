use super::{
    BrowserControl, PAGES, Tabs, add_tab, builtin, error, external::ExternalPage, on_ui,
    web_address,
};
use crate::commands::{ApplicationState, read_store, with_store};
use hanaloom_core::{
    AppError,
    browser::{
        BrowserCommand, BrowserControlCommand, BrowserControlState, BrowserKind, BrowserPage,
        BrowserTarget,
    },
};
use hanaloom_integrations::browser_tool::RequestedPage;
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tauri::{Emitter, Manager};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

#[derive(Default)]
pub(super) struct Targets {
    external: Mutex<HashMap<String, ExternalPage>>,
    locks: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    pending: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    pub(super) opening: Mutex<HashMap<String, (BrowserKind, oneshot::Sender<()>)>>,
}

impl Targets {
    pub fn external(&self, session: &str) -> Result<Option<ExternalPage>, AppError> {
        Ok(self
            .external
            .lock()
            .map_err(|_| error("无法读取浏览器目标。"))?
            .get(session)
            .cloned())
    }

    fn get_lock(
        locks: &Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
        session: &str,
    ) -> Result<Arc<AsyncMutex<()>>, AppError> {
        let mut locks = locks.lock().map_err(|_| error("无法切换浏览器目标。"))?;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(session).and_then(Weak::upgrade) {
            return Ok(lock);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(session.to_owned(), Arc::downgrade(&lock));
        Ok(lock)
    }

    pub fn lock(&self, session: &str) -> Result<Arc<AsyncMutex<()>>, AppError> {
        Self::get_lock(&self.locks, session)
    }

    pub fn actions(&self, session: &str) -> Result<Arc<AsyncMutex<()>>, AppError> {
        Self::get_lock(&self.pending, session)
    }
}

struct Opening<'a>(&'a Targets, &'a str);

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        if let Ok(mut opening) = self.0.opening.lock() {
            opening.remove(self.1);
        }
    }
}

// 连接完成之前退出函数时，及时关闭扩展接入或未打开完的任务窗口。
struct Pending {
    control: BrowserControl,
    session: String,
    page: ExternalPage,
    committed: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.committed && self.page.disconnect() {
            self.control.notify(&self.session);
        }
    }
}

impl BrowserControl {
    pub(super) fn cancel_builtin_openings(&self) {
        if let Ok(mut opening) = self.targets.opening.lock() {
            opening.retain(|_, (kind, _)| *kind != BrowserKind::Builtin);
        }
    }

    fn cancel_opening(&self, session: &str) {
        if let Ok(mut opening) = self.targets.opening.lock() {
            opening.remove(session);
        }
    }

    pub(super) fn clear_external(&self) {
        let pages = self
            .targets
            .external
            .lock()
            .map(|mut targets| std::mem::take(&mut *targets))
            .unwrap_or_default();
        for (id, page) in pages {
            page.disconnect();
            self.notify(&id);
        }
    }

    pub(super) fn stop_external(&self, session: &str) -> Result<bool, AppError> {
        let page = self
            .targets
            .external
            .lock()
            .map_err(|_| error("无法切换浏览器目标。"))?
            .remove(session);
        if let Some(page) = page {
            page.disconnect();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(crate) fn clear(&self, session: &str) {
        self.cancel_opening(session);
        let _ = self.revoke(session, None, true);
        for id in self.task_pages.clear(|id| id == session) {
            self.notify(&id);
        }
        let id = session.to_owned();
        let _ = self.app.run_on_main_thread(move || {
            PAGES.with_borrow_mut(|pages| pages.remove(&id));
        });
    }

    pub(crate) fn external_closed(&self, session: &str, id: &str) {
        if self
            .targets
            .external(session)
            .is_ok_and(|page| page.is_some_and(|page| page.id == id))
            && !self.revoke_target(session, id)
        {
            self.notify(session);
        }
    }

    pub(crate) fn prune_archived(&self, store: &hanaloom_core::Store) {
        for id in self
            .task_pages
            .clear(|id| store.desktop_session_open(id).is_err())
        {
            self.notify(&id);
        }
        let mut sessions = self.session_ids();
        if let Ok(targets) = self.targets.external.lock() {
            sessions.extend(targets.keys().cloned());
        }
        sessions.sort_unstable();
        sessions.dedup();
        for session in sessions {
            if store.desktop_session_open(&session).is_err() {
                self.clear(&session);
            }
        }
    }

    async fn session_target(&self, session: &str) -> Result<Option<BrowserTarget>, AppError> {
        if let Some(page) = self.targets.external(session)? {
            let ready = page.title.is_some();
            let connected = page.connected();
            Ok(Some(self.bind_state(
                session,
                BrowserTarget {
                    id: page.id,
                    kind: page.target,
                    title: page.title.unwrap_or_else(|| page.target.label().into()),
                    connected: connected && ready,
                    connecting: connected && !ready,
                    revision: None,
                    member: None,
                },
            )))
        } else if self.builtin_enabled() {
            let sid = session.to_owned();
            let control = self.clone();
            on_ui(&self.app, move || {
                Ok(PAGES.with_borrow(|pages| {
                    pages
                        .get(&sid)
                        .and_then(Tabs::active)
                        .map(|page| control.bind_state(&sid, page.target()))
                }))
            })
            .await
        } else {
            Ok(None)
        }
    }

    pub(crate) async fn snapshot(&self, session: String) -> Result<BrowserControlState, AppError> {
        Ok(BrowserControlState {
            target: self.session_target(&session).await?,
            task_pages: self.task_pages.targets(&session),
            session_id: session,
        })
    }

    pub(super) async fn open_for_member(
        &self,
        window: tauri::WebviewWindow,
        session: &str,
        request: RequestedPage,
    ) -> Result<String, AppError> {
        let lock = self.targets.lock(session)?;
        let _guard = lock.lock().await;
        let (send, cancelled) = oneshot::channel();
        self.targets
            .opening
            .lock()
            .map_err(|_| error("无法打开网页。"))?
            .insert(session.into(), (request.target, send));
        let _opening = Opening(&self.targets, session);
        let target = tokio::select! {
            biased;
            _ = cancelled => return Err(error("已停止打开网页。")),
            target = self.open_target(window, session, request) => target?,
        };
        let pending = self
            .targets
            .opening
            .lock()
            .map_err(|_| error("无法打开网页。"))?;
        if !pending.contains_key(session) {
            return Err(error("已停止打开网页。"));
        }
        self.handoff(session, &target)
    }

    async fn open_target(
        &self,
        window: tauri::WebviewWindow,
        session: &str,
        request: RequestedPage,
    ) -> Result<String, AppError> {
        self.require_agent_enabled()?;
        if request
            .url
            .as_deref()
            .is_some_and(|url| web_address(url).is_none())
        {
            return Err(error("请输入有效的 HTTP 或 HTTPS 网页地址。"));
        }
        if request.target != BrowserKind::Builtin {
            return self.open_external(session, request).await;
        }
        self.revoke(session, None, true)?;
        let url = request.url.ok_or_else(|| error("请输入网页地址。"))?;
        let page = builtin(window, session.to_owned(), BrowserCommand::Open { url })
            .await?
            .ok_or_else(|| error("未打开指定网页。"))?;
        let _ = self.app.emit_to("main", "browser-reveal", session);
        let id = page.target_id;
        tokio::time::timeout(Duration::from_secs(18), async {
            loop {
                let sid = session.to_owned();
                let target = id.clone();
                let ready = on_ui(&self.app, move || {
                    PAGES.with_borrow(|sessions| {
                        let page = sessions
                            .get(&sid)
                            .and_then(Tabs::active)
                            .filter(|p| p.id == target)
                            .ok_or_else(|| error("网页已关闭。"))?;
                        Ok(!page.loading.get()
                            && page.view.url().ok().and_then(|u| web_address(&u)).is_some())
                    })
                })
                .await?;
                if ready {
                    return Ok::<(), AppError>(());
                }
                tokio::time::sleep(Duration::from_millis(60)).await;
            }
        })
        .await
        .map_err(|_| error("网页仍在加载，请检查页面后继续。"))??;
        if !self.builtin_enabled() {
            return Err(error("内置浏览器已在设置中关闭。"));
        }
        Ok(id)
    }

    async fn open_external(
        &self,
        session: &str,
        request: RequestedPage,
    ) -> Result<String, AppError> {
        let attach = request.url.is_none();
        if let Some(page) = self.targets.external(session)?
            && page.attached
            && attach
            && page.target == request.target
            && page.connected()
            && page.title.is_some()
        {
            self.revoke(session, None, false)?;
            return Ok(page.id);
        }
        self.revoke(session, None, true)?;
        let dir = self
            .app
            .path()
            .app_local_data_dir()
            .map_err(|_| error("无法读取浏览器组件目录。"))?;
        let page = ExternalPage::start(
            &dir,
            request.target,
            self.app.clone(),
            session.to_owned(),
            attach,
        )
        .await?;
        let mut pending = Pending {
            control: self.clone(),
            session: session.to_owned(),
            page: page.clone(),
            committed: false,
        };
        {
            let mut external = self
                .targets
                .external
                .lock()
                .map_err(|_| error("无法保存浏览器目标。"))?;
            self.require_agent_enabled()?;
            external.insert(session.to_owned(), page.clone());
        }
        self.notify(session);
        let command = match request.url {
            Some(url) => json!({"op":"open","url":url}),
            None => json!({"op":"attach"}),
        };
        let control = self.clone();
        let response = page
            .request(command, Box::new(move || control.require_agent_enabled()))
            .await?;
        {
            let mut external = self
                .targets
                .external
                .lock()
                .map_err(|_| error("无法保存浏览器目标。"))?;
            self.require_agent_enabled()?;
            let entry = external
                .get_mut(session)
                .filter(|entry| entry.id == page.id && entry.connected())
                .ok_or_else(|| error("浏览器连接已停止。"))?;
            entry.title = Some(response["title"].as_str().unwrap_or_default().to_owned());
        }
        pending.committed = true;
        Ok(page.id)
    }
}

pub(super) async fn open_link(
    window: tauri::WebviewWindow,
    session: String,
    origin: String,
    url: tauri::Url,
) -> Result<(), AppError> {
    let control = window.state::<BrowserControl>().inner().clone();
    let lock = control.targets.lock(&session)?;
    let _guard = lock.lock().await;
    let handle = window.app_handle().clone();
    on_ui(&handle, move || {
        if !control.builtin_enabled() {
            return Ok(());
        }
        let active = PAGES.with_borrow(|sessions| {
            sessions
                .get(&session)
                .and_then(Tabs::active)
                .is_some_and(|p| p.id == origin)
        });
        if active {
            control.revoke_target(&session, &origin);
            add_tab(&window, &session, Some(&url))?;
            control.notify(&session);
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn browser_page(
    window: tauri::WebviewWindow,
    session_id: String,
    action: BrowserCommand,
) -> Result<Option<BrowserPage>, AppError> {
    let state = window.state::<ApplicationState>();
    let updating = !matches!(action, BrowserCommand::State);
    let session = with_store(&state, move |store| {
        if updating {
            store.active_desktop_session(&session_id)
        } else {
            store.root_session(&session_id)
        }
    })
    .await?;
    if !updating {
        return builtin(window, session, action).await;
    }
    let control = window.state::<BrowserControl>().inner().clone();
    let lock = control.targets.lock(&session)?;
    let _guard = lock
        .try_lock()
        .map_err(|_| error("正在连接浏览器，请先等待或停止。"))?;
    builtin(window, session, action).await
}

#[tauri::command]
pub async fn browser_control(
    window: tauri::WebviewWindow,
    session_id: String,
    action: BrowserControlCommand,
) -> Result<Option<BrowserControlState>, AppError> {
    let state = window.state::<ApplicationState>();
    let control = window.state::<BrowserControl>().inner().clone();
    if matches!(action, BrowserControlCommand::State) {
        let session = read_store(&state, move |store| store.root_session(&session_id)).await?;
        return control.snapshot(session).await.map(Some);
    }
    let session = with_store(&state, move |store| {
        store.active_desktop_session(&session_id)
    })
    .await?;
    match action {
        BrowserControlCommand::State => unreachable!(),
        BrowserControlCommand::TakeControl => {
            control.cancel_opening(&session);
            control.revoke(&session, None, false)?;
        }
        BrowserControlCommand::Stop => {
            control.cancel_opening(&session);
            control.revoke(&session, None, true)?;
        }
        BrowserControlCommand::StopTaskPage { run_id } => {
            control.stop_task_page(&session, &run_id, None)?;
        }
        BrowserControlCommand::GiveControl => {
            let lock = control.targets.lock(&session)?;
            let _guard = lock
                .try_lock()
                .map_err(|_| error("正在连接浏览器，请先等待或停止。"))?;
            let target = control
                .session_target(&session)
                .await?
                .filter(|target| target.connected)
                .ok_or_else(|| error("先在当前会话打开网页。"))?;
            control.handoff(&session, &target.id)?;
        }
    }
    // 写入已通知订阅方，统一由状态查询读取实际目标。
    Ok(None)
}

#[tauri::command]
pub async fn browser_task_preview(
    control: tauri::State<'_, BrowserControl>,
    session_id: String,
    run_id: uuid::Uuid,
) -> Result<String, AppError> {
    control
        .task_page_preview(&session_id, &run_id.to_string(), None)
        .await
}
