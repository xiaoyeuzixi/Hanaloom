use super::{
    PAGES, Tabs,
    commands::Targets,
    error, on_ui,
    task_pages::{TaskPage, TaskPages},
    web_address,
};
use crate::commands::{ApplicationState, read_store, with_store};
use hanaloom_core::{
    AppError, ChatRun, PermissionMode,
    browser::{AssignedPage, BrowserControlState, BrowserTarget, PageAction},
    control_history::ControlSurface,
};
use hanaloom_integrations::browser_tool::{BrowserHost, BrowserLease, RequestedPage};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::{Emitter, Manager};

pub(super) type LeaseGuard = Box<dyn FnOnce() -> Result<(), AppError> + Send>;

#[derive(Clone, PartialEq, Eq)]
enum Operator {
    Member(String, String),
    External(u32),
}

impl Operator {
    fn name(&self) -> &str {
        match self {
            Self::Member(_, name) => name,
            Self::External(_) => "外部 MCP",
        }
    }

    fn observation_scope(&self, revision: &str) -> String {
        match self {
            Self::Member(run, _) => format!("{revision}/run/{run}"),
            Self::External(pid) => format!("{revision}/mcp/{pid}"),
        }
    }
}

struct Receipt {
    request: uuid::Uuid,
    action: PageAction,
    result: Result<Value, AppError>,
}

struct Lease {
    id: String,
    target: String,
    operator: Option<Operator>,
    receipts: VecDeque<Receipt>,
}

#[derive(Clone)]
pub struct BrowserControl {
    pub(super) app: tauri::AppHandle,
    pub(super) targets: Arc<Targets>,
    pub(super) task_pages: Arc<TaskPages>,
    leases: Arc<Mutex<HashMap<String, Lease>>>,
    builtin_enabled: Arc<AtomicBool>,
    agent_enabled: Arc<AtomicBool>,
}

impl BrowserControl {
    pub fn new(app: tauri::AppHandle) -> Self {
        Self {
            app,
            targets: Arc::default(),
            task_pages: Arc::default(),
            leases: Arc::default(),
            builtin_enabled: Arc::new(AtomicBool::new(true)),
            agent_enabled: Arc::new(AtomicBool::new(true)),
        }
    }

    pub(crate) fn configure(&self, settings: hanaloom_core::DesktopTools) {
        let builtin_changed = self
            .builtin_enabled
            .swap(settings.builtin_browser, Ordering::AcqRel);
        let agent_changed = self
            .agent_enabled
            .swap(settings.browser_control, Ordering::AcqRel);
        if agent_changed && !settings.browser_control {
            self.clear_authorizations();
        }
        if builtin_changed && !settings.builtin_browser {
            self.cancel_builtin_openings();
            let control = self.clone();
            let _ = self.app.run_on_main_thread(move || {
                if !control.builtin_enabled() {
                    // 先清空本地标签，再从锁外通知。外部选页的控制权独立保留。
                    let ids = PAGES.with_borrow_mut(|pages| {
                        pages
                            .drain()
                            .filter_map(|(session, tabs)| {
                                tabs.active().map(|page| (session, page.id.clone()))
                            })
                            .collect::<Vec<_>>()
                    });
                    for (session, target) in ids {
                        control.revoke_target(&session, &target);
                        control.notify(&session);
                    }
                }
            });
        }
    }

    pub(super) fn builtin_enabled(&self) -> bool {
        self.builtin_enabled.load(Ordering::Acquire)
    }

    pub(super) fn require_agent_enabled(&self) -> Result<(), AppError> {
        if self.agent_enabled.load(Ordering::Acquire) {
            return Ok(());
        }
        Err(error("Agent 联网已在设置中关闭。"))
    }

    pub(super) fn bind_state(&self, session: &str, mut target: BrowserTarget) -> BrowserTarget {
        if target.connected
            && self.require_agent_enabled().is_ok()
            && let Ok(leases) = self.leases.lock()
            && let Some(lease) = leases
                .get(session)
                .filter(|lease| lease.target == target.id)
        {
            target.revision = Some(lease.id.clone());
            target.member = lease.operator.as_ref().map(|owner| owner.name().into());
        }
        target
    }

    pub(super) fn handoff(&self, session: &str, target: &str) -> Result<String, AppError> {
        let mut leases = self
            .leases
            .lock()
            .map_err(|_| error("无法更新网页控制权。"))?;
        self.require_agent_enabled()?;
        let revision = uuid::Uuid::new_v4().to_string();
        leases.insert(
            session.into(),
            Lease {
                id: revision.clone(),
                target: target.into(),
                operator: None,
                receipts: VecDeque::new(),
            },
        );
        drop(leases);
        self.notify(session);
        Ok(revision)
    }

    pub(super) fn revoke(
        &self,
        session: &str,
        revision: Option<&str>,
        stop: bool,
    ) -> Result<(), AppError> {
        let mut leases = self
            .leases
            .lock()
            .map_err(|_| error("无法收回网页控制权。"))?;
        if revision.is_some_and(|id| leases.get(session).is_none_or(|lease| lease.id != id)) {
            return Err(error("网页控制状态已更新，请重新查看。"));
        }
        let removed = leases.remove(session).is_some();
        drop(leases);
        let stopped = stop && self.stop_external(session)?;
        if removed || stopped {
            self.notify(session);
        }
        Ok(())
    }

    pub(super) fn revoke_target(&self, session: &str, target: &str) -> bool {
        if let Ok(mut leases) = self.leases.lock()
            && leases
                .get(session)
                .is_some_and(|lease| lease.target == target)
        {
            leases.remove(session);
            drop(leases);
            self.notify(session);
            return true;
        }
        false
    }

    pub(super) fn session_ids(&self) -> Vec<String> {
        self.leases
            .lock()
            .map(|leases| leases.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn clear_authorizations(&self) {
        let Ok(mut opening) = self.targets.opening.lock() else {
            return;
        };
        opening.clear();
        let sessions = self
            .leases
            .lock()
            .map(|mut all| all.drain().map(|(id, _)| id).collect::<Vec<_>>())
            .unwrap_or_default();
        drop(opening);
        for session in sessions {
            self.notify(&session);
        }
        self.clear_external();
        for session in self.task_pages.clear(|_| true) {
            self.notify(&session);
        }
    }

    pub(crate) fn release_external(&self) {
        let Ok(mut leases) = self.leases.lock() else {
            return;
        };
        let sessions = leases
            .extract_if(|_, lease| matches!(lease.operator, Some(Operator::External(_))))
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        drop(leases);
        for id in sessions {
            self.notify(&id);
        }
    }

    pub(super) fn notify(&self, session: &str) {
        let _ = self.app.emit_to("main", "browser-page-changed", session);
    }

    pub(crate) fn stop_task_page(
        &self,
        session: &str,
        run: &str,
        epoch: Option<u64>,
    ) -> Result<(), AppError> {
        with_session(&self.app, session, epoch, || {
            if self.task_pages.remove(session, run) {
                self.notify(session);
                Ok(())
            } else {
                Err(error("该分工已结束或网页已停止。"))
            }
        })
    }

    async fn authorized_task_page(
        &self,
        session: &str,
        run: &str,
        epoch: Option<u64>,
    ) -> Result<TaskPage, AppError> {
        let control = self.clone();
        let session = session.to_owned();
        let run = run.to_owned();
        read_store(&self.app.state::<ApplicationState>(), move |store| {
            if epoch.is_some() {
                store.external_collaboration_epoch(epoch)?;
            }
            store.desktop_session_open(&session)?;
            control.require_agent_enabled()?;
            control.task_pages.get(&session, &run)
        })
        .await
    }

    pub(crate) async fn task_page_preview(
        &self,
        session: &str,
        run: &str,
        epoch: Option<u64>,
    ) -> Result<String, AppError> {
        let page = self.authorized_task_page(session, run, epoch).await?;
        let image = page.call(json!({"op":"preview"}), 4).await?;
        self.authorized_task_page(session, run, epoch).await?;
        if let Value::String(image) = image {
            Ok(image)
        } else {
            Err(error("网页没有返回画面。"))
        }
    }

    async fn open_run_page(
        &self,
        session: &str,
        run: &ChatRun,
        assignment: &AssignedPage,
    ) -> Result<(), AppError> {
        self.require_agent_enabled()?;
        let data = self
            .app
            .path()
            .app_local_data_dir()
            .map_err(|_| error("无法读取浏览器组件目录。"))?;
        let page = self
            .task_pages
            .prepare(&data, session, run, assignment)
            .await?;
        with_session(&self.app, session, None, || {
            self.require_agent_enabled()?;
            self.task_pages.register(page.clone())?;
            self.require_agent_enabled()
        })?;
        self.notify(session);
        let result = page
            .call(
                json!({"op":"open","url":assignment.url,"kind":assignment.kind}),
                42,
            )
            .await?;
        self.task_pages
            .ready(&run.id, result["title"].as_str().unwrap_or_default())?;
        self.notify(session);
        Ok(())
    }

    async fn run_page_action(
        &self,
        session: &str,
        run: &str,
        action: PageAction,
    ) -> Result<String, AppError> {
        let page = self.authorized_task_page(session, run, None).await?;
        if !page.interact && matches!(action, PageAction::Click { .. } | PageAction::Select { .. })
        {
            return Err(error(
                "这个旧任务的网页仅供观察和滚动。可用 open 打开独立网页。",
            ));
        }
        let result = page
            .call(
                json!({"op":"act","action":action,"token":uuid::Uuid::new_v4()}),
                22,
            )
            .await?;
        if result["ok"] != true {
            let reason = result["reason"]
                .as_str()
                .unwrap_or("网页已变动，请重新观察。");
            return Err(if result["code"] == "staleObservation" {
                AppError::new("browser_observation", reason)
            } else {
                error(reason)
            });
        }
        Ok(result.to_string())
    }

    fn matching(lease: &Lease, id: &str, target: &str) -> bool {
        lease.id == id && lease.target == target
    }

    fn claim(
        &self,
        session: &str,
        revision: &str,
        target: &str,
        operator: Operator,
    ) -> Result<(), AppError> {
        let mut leases = self
            .leases
            .lock()
            .map_err(|_| error("无法读取网页控制权。"))?;
        self.require_agent_enabled()?;
        let current = leases
            .get_mut(session)
            .filter(|lease| Self::matching(lease, revision, target))
            .ok_or_else(|| error("网页控制权已变更，请重新观察。"))?;
        if let Some(owner) = &current.operator {
            return if *owner == operator {
                Ok(())
            } else {
                Err(error("另一位成员或客户端正在操作此页。"))
            };
        }
        current.operator = Some(operator);
        drop(leases);
        self.notify(session);
        Ok(())
    }

    fn authorized_target(&self, session: &str, revision: &str) -> Result<String, AppError> {
        self.require_agent_enabled()?;
        self.leases
            .lock()
            .ok()
            .and_then(|all| {
                all.get(session)
                    .filter(|lease| lease.id == revision)
                    .map(|lease| lease.target.clone())
            })
            .ok_or_else(|| error("用户已接管，网页操作已停止。"))
    }

    async fn perform(
        &self,
        session: &str,
        revision: &str,
        action: PageAction,
        operator: Operator,
        external: Option<(u64, Arc<AtomicBool>)>,
    ) -> Result<Value, AppError> {
        let target = self.authorized_target(session, revision)?;
        let writes = !matches!(action, PageAction::Observe { .. });
        let scope = operator.observation_scope(revision);
        let key = revision.to_owned();
        let sid = session.to_owned();
        let control = self.clone();
        let expected = target.clone();
        let epoch = external.as_ref().map(|(epoch, _)| *epoch);
        let dispatch_status = external.as_ref().map(|(_, status)| status.clone());
        let guard = move || {
            // 在同一次状态锁内检查全局权限和登记操作方，使降权能收回已登记的控制权。
            with_session(&control.app, &sid, epoch, || {
                control.claim(&sid, &key, &expected, operator)?;
                if writes && let Some(dispatched) = dispatch_status {
                    dispatched.store(true, Ordering::Release);
                }
                Ok(())
            })
        };
        let token = uuid::Uuid::new_v4().to_string();
        let result = if let Some(external) = self
            .targets
            .external(session)?
            .filter(|entry| entry.id == target)
        {
            external
                .request(
                    serde_json::json!({"op":"act","action":action,"lease":scope,"token":token}),
                    Box::new(guard),
                )
                .await?
        } else {
            let arguments = serde_json::to_string(&(action, scope, token))
                .map_err(|_| error("网页动作格式无效。"))?;
            let script = format!("({})({arguments})", include_str!("page-action.js"));
            let sid = session.to_owned();
            let control = self.clone();
            let (send, receive) = tokio::sync::oneshot::channel();
            on_ui(&self.app, move || {
                // 已排队的请求在取消后不能投递到网页。
                if send.is_closed() {
                    return Err(error("本轮网页操作已取消。"));
                }
                if !control.builtin_enabled() {
                    return Err(error("内置浏览器已在设置中关闭。"));
                }
                guard()?;
                PAGES.with_borrow(|pages| {
                    let page = pages
                        .get(&sid)
                        .and_then(Tabs::active)
                        .filter(|page| page.id == target)
                        .ok_or_else(|| error("当前网页已关闭或切换。"))?;
                    if page
                        .view
                        .url()
                        .ok()
                        .and_then(|url| web_address(&url))
                        .is_none()
                    {
                        return Err(error("网页尚未加载完成。"));
                    }
                    let reply = std::cell::Cell::new(Some(send));
                    page.view
                        .evaluate_script_with_callback(&script, move |result| {
                            if let Some(send) = reply.take() {
                                let _ = send.send(result);
                            }
                        })
                        .map_err(|_| error("网页操作未取得回执，请重新观察页面。"))
                })
            })
            .await?;
            let result = tokio::time::timeout(Duration::from_secs(8), receive)
                .await
                .map_err(|_| error("网页响应超时，请核对当前页面。"))?
                .map_err(|_| error("网页已断开。"))?;
            serde_json::from_str(&result).map_err(|_| error("网页未返回有效观察。"))?
        };
        // 已经投递的点击可能成功，只有观察正文必须在交接后丢弃。
        if result.get("observation").is_some() {
            with_session(&self.app, session, epoch, || {
                self.authorized_target(session, revision).map(drop)
            })?;
        }
        if result["ok"] != true {
            if result["ok"] == false
                && let Some((_, dispatched)) = external
            {
                dispatched.store(false, Ordering::Release);
            }
            return Err(error(
                result["reason"]
                    .as_str()
                    .unwrap_or("网页已变动，请重新观察。"),
            ));
        }
        Ok(result)
    }

    pub(crate) async fn external_action(
        &self,
        session: String,
        revision: uuid::Uuid,
        request: uuid::Uuid,
        action: PageAction,
        access: (u64, u32),
    ) -> Result<Value, AppError> {
        let (epoch, pid) = access;
        let revision = revision.to_string();
        let lock = self.targets.actions(&session)?;
        let action_guard = lock.lock_owned().await;
        let state = self.app.state::<ApplicationState>();
        let control = self.clone();
        let (session, revision, action, receipt) = with_store(&state, move |store| {
            store.external_collaboration_epoch(Some(epoch))?;
            store.desktop_session_open(&session)?;
            let leases = control
                .leases
                .lock()
                .map_err(|_| error("无法读取网页控制权。"))?;
            let lease = leases
                .get(&session)
                .filter(|lease| lease.id == revision)
                .ok_or_else(|| error("用户已接管，网页操作已停止。"))?;
            if lease
                .operator
                .as_ref()
                .is_some_and(|owner| *owner != Operator::External(pid))
            {
                return Err(error("另一位成员或客户端正在操作此页。"));
            }
            if let Some(entry) = lease.receipts.iter().find(|entry| entry.request == request) {
                let cached = if entry.action == action {
                    entry.result.clone()
                } else {
                    Err(error("请求标识已用于另一项网页动作。"))
                };
                return Ok((session, revision, action, Err(cached)));
            }
            let receipt = store.begin_external_control(
                &session,
                &revision,
                &request.to_string(),
                ControlSurface::Browser,
                action.label(),
            )?;
            Ok((session, revision, action, Ok(receipt)))
        })
        .await?;
        let receipt = match receipt {
            Ok(sequence) => sequence,
            Err(cached) => return cached,
        };
        crate::control_history::notify(&self.app, &session);
        let operator = Operator::External(pid);
        let dispatched = Arc::new(AtomicBool::new(false));
        let result = self
            .perform(
                &session,
                &revision,
                action.clone(),
                operator.clone(),
                Some((epoch, dispatched.clone())),
            )
            .await;
        let control = self.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let _guard = action_guard;
            let result = crate::control_history::settle(
                &control.app,
                &session,
                receipt,
                result,
                dispatched.load(Ordering::Acquire),
                false,
            );
            if let Ok(mut all) = control.leases.lock()
                && let Some(lease) = all.get_mut(&session)
                && lease.id == revision
                && lease.operator.as_ref() == Some(&operator)
            {
                if lease.receipts.len() >= 64 {
                    lease.receipts.pop_front();
                }
                lease.receipts.push_back(Receipt {
                    request,
                    action,
                    result: result.clone(),
                });
            }
            result
        })
        .await
        .map_err(|_| error("网页操作回执处理已中断。"))?
    }

    pub(crate) async fn external_revoke(
        &self,
        session: String,
        revision: uuid::Uuid,
        stop: bool,
        epoch: u64,
    ) -> Result<BrowserControlState, AppError> {
        let revision = revision.to_string();
        let lock = self.targets.lock(&session)?;
        let _guard = lock
            .try_lock()
            .map_err(|_| error("正在切换浏览器目标，请重新查看。"))?;
        with_session(&self.app, &session, Some(epoch), || {
            self.revoke(&session, Some(&revision), stop)
        })?;
        self.snapshot(session).await
    }
}

fn with_session<T>(
    app: &tauri::AppHandle,
    id: &str,
    epoch: Option<u64>,
    action: impl FnOnce() -> Result<T, AppError>,
) -> Result<T, AppError> {
    let shared = app.state::<ApplicationState>();
    let store = shared.0.lock().map_err(|_| error("无法核对会话权限。"))?;
    let store = store.as_ref().map_err(Clone::clone)?;
    if epoch.is_some() {
        store.external_collaboration_epoch(epoch)?;
    }
    store.desktop_session_open(id)?;
    action()
}

impl BrowserHost for BrowserControl {
    fn preview_project<'a>(
        &'a self,
        root: &'a std::path::Path,
        preview: &'a hanaloom_integrations::browser_tool::ProjectPreview,
    ) -> Pin<Box<dyn Future<Output = Result<String, AppError>> + Send + 'a>> {
        Box::pin(async move {
            self.require_agent_enabled()?;
            let data = self
                .app
                .path()
                .app_local_data_dir()
                .map_err(|_| error("无法读取应用目录。"))?;
            let (mut command, driver) = super::runtime::prepare_preview(&data).await?;
            self.require_agent_enabled()?;
            let file = if preview.save {
                format!("review/preview-{}.png", uuid::Uuid::new_v4().simple())
            } else {
                String::new()
            };
            command
                .args(["-e", include_str!("project-preview.cjs")])
                .arg(driver)
                .arg(root)
                .arg(&preview.entry)
                .arg(&file)
                .arg(if preview.orbit {
                    "orbit"
                } else if preview.image {
                    "page"
                } else {
                    "measure"
                })
                .arg(preview.width.to_string())
                .arg(preview.height.to_string())
                .arg(
                    serde_json::to_string(&preview.steps)
                        .map_err(|_| error("预览操作格式无效。"))?,
                )
                .arg(
                    preview
                        .local_port
                        .map(|p| p.to_string())
                        .unwrap_or_default(),
                );
            let output = tokio::time::timeout(Duration::from_secs(60), command.output())
                .await
                .map_err(|_| error("页面渲染超时，请检查入口文件和依赖加载。"))?
                .map_err(|_| error("无法启动页面渲染。"))?;
            if !output.status.success() || (preview.save && !root.join(&file).is_file()) {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let reason = stderr
                    .lines()
                    .last()
                    .unwrap_or("请检查入口、资源路径及项目预览内核。");
                return Err(error(&format!(
                    "页面渲染失败。{}",
                    reason.chars().take(240).collect::<String>()
                )));
            }
            String::from_utf8(output.stdout).map_err(|_| error("无法读取浏览器渲染回执。"))
        })
    }

    fn lease(&self, session: &str) -> Option<String> {
        self.require_agent_enabled().ok()?;
        self.leases.lock().ok()?.get(session).map(|l| l.id.clone())
    }

    fn release_run(&self, session: &str, lease: &BrowserLease, run: &str) {
        if self.task_pages.remove(session, run) {
            self.notify(session);
        }
        let Some(lease) = lease.0.lock().ok().and_then(|key| key.clone()) else {
            return;
        };
        if let Ok(mut all) = self.leases.lock()
            && let Some(entry) = all.get_mut(session)
            && entry.id == lease
            && matches!(&entry.operator, Some(Operator::Member(id, _)) if id == run)
        {
            entry.operator = None;
            drop(all);
            self.notify(session);
        }
    }

    fn act<'a>(
        &'a self,
        session: &'a str,
        lease: &'a BrowserLease,
        run: &'a ChatRun,
        action: PageAction,
    ) -> Pin<Box<dyn Future<Output = Result<String, AppError>> + Send + 'a>> {
        Box::pin(async move {
            if run.member.permission == PermissionMode::ReadOnly
                && matches!(action, PageAction::Click { .. } | PageAction::Select { .. })
            {
                return Err(error("只读权限可观察或滚动当前网页。"));
            }
            if let PageAction::Open { ref url, target } = action {
                let url = hanaloom_core::browser::task_address(url)
                    .ok_or_else(|| error("请输入有效的 HTTP 或 HTTPS 网页地址。"))?;
                self.require_agent_enabled()?;
                if let Some(target) = target {
                    if run.peer.is_some() {
                        return Err(error("协作者只能打开独立网页，请省略 target。"));
                    }
                    let window = self
                        .app
                        .get_webview_window("main")
                        .ok_or_else(|| error("主窗口已关闭。"))?;
                    let request = RequestedPage {
                        target,
                        url: Some(url.to_string()),
                    };
                    let key = self.open_for_member(window, session, request).await?;
                    self.task_pages.remove(session, &run.id);
                    *lease.0.lock().map_err(|_| error("无法读取页面状态。"))? = Some(key.clone());
                    let operator = Operator::Member(run.id.clone(), run.member.name.clone());
                    return self
                        .perform(
                            session,
                            &key,
                            PageAction::Observe { position: None },
                            operator,
                            None,
                        )
                        .await
                        .map(|v| v.to_string());
                }
                self.task_pages.remove(session, &run.id);
                let page = AssignedPage {
                    number: 1,
                    kind: hanaloom_core::browser::BrowserKind::Edge,
                    url: url.to_string(),
                    interact: run.member.permission != PermissionMode::ReadOnly,
                    instructions: String::new(),
                };
                if let Err(error) = self.open_run_page(session, run, &page).await {
                    if self.task_pages.remove(session, &run.id) {
                        self.notify(session);
                    }
                    return Err(error);
                }
                return self
                    .run_page_action(session, &run.id, PageAction::Observe { position: None })
                    .await;
            }
            if self.task_pages.get(session, &run.id).is_ok() {
                return self.run_page_action(session, &run.id, action).await;
            }
            let Some(lease) = lease
                .0
                .lock()
                .map_err(|_| error("无法读取页面状态。"))?
                .clone()
            else {
                self.require_agent_enabled()?;
                return Err(error("可用 open 打开本次运行的独立网页，再读取或操作。"));
            };
            let lock = self.targets.actions(session)?;
            let _guard = lock.lock().await;
            let operator = Operator::Member(run.id.clone(), run.member.name.clone());
            self.perform(session, &lease, action, operator, None)
                .await
                .map(|result| result.to_string())
        })
    }
}
