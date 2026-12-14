//! 一个窗口只属于一个原会话。用户交还控制时签发新的操作版本。
mod adapter;
mod native;
mod preview;
mod visual;

use crate::commands::{ApplicationState, with_store};
use hanaloom_core::{
    AppError, ChatRun, ChatStatus, PermissionMode, Store,
    control_history::ControlSurface,
    desktop::{DesktopAction, DesktopCommand, DesktopState, DesktopTarget, DesktopWindow},
};
use hanaloom_integrations::desktop_tool::{
    DesktopHost, DesktopReply, supports_visual_observation, windows_mcp,
};
use native::{Binding, Identity};
use preview::Preview;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager, State, ipc::Response};

fn error(message: &str) -> AppError {
    AppError::new("desktop_control", message)
}
fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Actor {
    Member(String, String),
    External { pid: u32, epoch: u64 },
}

impl Actor {
    fn with_authority<T>(
        &self,
        store: &Store,
        session: &str,
        action: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        if let Self::External { epoch, .. } = self {
            store.external_collaboration_epoch(Some(*epoch))?;
        }
        store.desktop_session_open(session)?;
        if let Self::Member(run, _) = self
            && !store
                .chat_run(run)?
                .filter(|run| run.status == ChatStatus::Running)
                .map(|run| store.root_session(&run.session_id))
                .transpose()?
                .is_some_and(|root| root == session)
        {
            return Err(error("此成员已结束运行。"));
        }
        action()
    }
}

struct Observation {
    id: String,
    actor: Actor,
    data: ObservationData,
}

enum ObservationData {
    Controls(Vec<Value>),
    Frame(Arc<visual::Frame>),
}

enum PreparedAction {
    Controls(Option<Value>),
    Capture,
    Click(Arc<visual::Frame>, u16, u16),
}

struct Record {
    id: String,
    actor: Actor,
    action: DesktopAction,
    result: Result<Value, AppError>,
}

struct Target {
    binding: Arc<Binding>,
    revision: String,
    granted: bool,
    owner: Option<Actor>,
    in_flight: Option<String>,
    stopping: bool,
    observation: Option<Observation>,
    records: VecDeque<Record>,
    preview: Option<Preview>,
    preview_request: (u64, bool),
    visible: bool,
    last_action: Option<String>,
}

impl Target {
    fn new(binding: Arc<Binding>) -> Self {
        Self {
            binding,
            revision: new_id(),
            granted: false,
            owner: None,
            in_flight: None,
            stopping: false,
            observation: None,
            records: VecDeque::new(),
            preview: None,
            preview_request: (0, false),
            visible: true,
            last_action: None,
        }
    }

    fn handoff(&mut self, grant: bool) -> Result<(), AppError> {
        if grant {
            self.binding.validate()?;
            if self.in_flight.is_some() {
                return Err(error("正在确认前一个窗口动作，请稍后交还。"));
            }
            if self.binding.has_owned_dialog() {
                return Err(error("请先在原窗口处理已打开的对话框。"));
            }
        }
        self.granted = grant;
        self.revision = new_id();
        self.owner = None;
        self.observation = None;
        self.records.clear();
        Ok(())
    }

    fn status(&self) -> DesktopTarget {
        let member = match &self.owner {
            Some(Actor::Member(_, label)) => Some(label.clone()),
            Some(Actor::External { .. }) => Some("外部 MCP".into()),
            None => None,
        };
        DesktopTarget {
            window: self.binding.window.clone(),
            revision: self.revision.clone(),
            agent_enabled: self.visible && self.granted,
            member,
            busy: self.in_flight.is_some(),
            connected: self.visible,
            last_action: self.last_action.clone(),
        }
    }

    fn close_preview(&mut self) {
        self.preview_request.1 = false;
        self.preview = None;
    }

    fn observe_as(&self, actor: &Actor, id: &str) -> Option<&ObservationData> {
        self.observation
            .as_ref()
            .filter(|seen| seen.id == id && seen.actor == *actor)
            .map(|seen| &seen.data)
    }

    fn frame_as(&self, actor: &Actor, id: &str) -> Result<&Arc<visual::Frame>, AppError> {
        match self.observe_as(actor, id) {
            Some(ObservationData::Frame(frame)) => Ok(frame),
            _ => Err(visual::refresh_frame()),
        }
    }

    fn prepare_action(
        &self,
        actor: &Actor,
        action: &DesktopAction,
    ) -> Result<PreparedAction, AppError> {
        match action {
            DesktopAction::Observe => Ok(PreparedAction::Controls(None)),
            DesktopAction::Capture => Ok(PreparedAction::Capture),
            DesktopAction::ClickAt { observation, x, y } => {
                let frame = self.frame_as(actor, observation)?;
                Ok(PreparedAction::Click(frame.clone(), *x, *y))
            }
            DesktopAction::Invoke {
                observation,
                element,
            }
            | DesktopAction::SetText {
                observation,
                element,
                ..
            }
            | DesktopAction::Scroll {
                observation,
                element,
                ..
            } => {
                let key = match self.observe_as(actor, observation) {
                    Some(ObservationData::Controls(keys)) => {
                        keys.get(usize::from(*element).wrapping_sub(1))
                    }
                    _ => None,
                }
                .ok_or_else(|| error("控件观察已失效，请重新观察窗口。"))?;
                Ok(PreparedAction::Controls(Some(key.clone())))
            }
        }
    }
}

type WindowChoices = Vec<(DesktopWindow, Identity)>;

#[derive(Default)]
struct Session {
    choices: Option<(Instant, WindowChoices)>,
    target: Option<Target>,
}

#[derive(Clone)]
pub struct DesktopControl {
    app: tauri::AppHandle,
    data: PathBuf,
    prepared: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
    install: Arc<tokio::sync::Mutex<()>>,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
}

impl DesktopControl {
    pub fn new(app: tauri::AppHandle, data: PathBuf) -> Self {
        let data = data.join("desktop-tools");
        Self {
            app,
            prepared: Arc::new(AtomicBool::new(windows_mcp::ready(&data))),
            enabled: Arc::new(AtomicBool::new(true)),
            data,
            install: Arc::default(),
            sessions: Arc::default(),
        }
    }

    async fn prepare(&self) -> Result<(), AppError> {
        self.require_enabled()?;
        let _pending = self.install.lock().await;
        windows_mcp::install(self.data.clone()).await?;
        self.prepared.store(true, Ordering::Release);
        Ok(())
    }

    pub(crate) fn set_enabled(&self, enabled: bool) {
        if self.enabled.swap(enabled, Ordering::AcqRel) && !enabled {
            self.clear_all();
        }
    }

    fn require_enabled(&self) -> Result<(), AppError> {
        if self.enabled.load(Ordering::Acquire) {
            return Ok(());
        }
        Err(error("桌面操控已在设置中关闭。"))
    }

    fn notify(&self, session: &str) {
        let _ = self.app.emit_to("main", "desktop-changed", session);
    }

    fn sessions(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, Session>>, AppError> {
        self.sessions
            .lock()
            .map_err(|_| error("无法读取窗口控制状态。"))
    }

    fn target<T>(
        &self,
        session: &str,
        use_target: impl FnOnce(&mut Target) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut sessions = self.sessions()?;
        let target = sessions
            .get_mut(session)
            .and_then(|entry| entry.target.as_mut())
            .ok_or_else(|| error("请在当前会话选择并授权一个窗口。"))?;
        use_target(target)
    }

    fn refresh_visibility(&self, session: &str, target: &mut Target) -> bool {
        let visible = target.binding.visible();
        if visible != target.visible {
            target.visible = visible;
            if !visible {
                let _ = target.handoff(false);
                target.close_preview();
            }
            // MCP 或预览先读到的变化也必须通知会话，轮询可能只会看到新状态。
            self.notify(session);
        }
        visible
    }

    pub fn state(&self, session: &str) -> Result<Option<DesktopTarget>, AppError> {
        Ok(self
            .sessions()?
            .get_mut(session)
            .and_then(|entry| entry.target.as_mut())
            .map(|target| {
                self.refresh_visibility(session, target);
                target.status()
            }))
    }

    pub fn snapshot(&self, session: String) -> Result<DesktopState, AppError> {
        Ok(DesktopState {
            target: self.state(&session)?,
            session_id: session,
            prepared: self.prepared.load(Ordering::Acquire),
        })
    }

    fn select(&self, session: &str, id: &str) -> Result<(), AppError> {
        self.require_enabled()?;
        let mut sessions = self.sessions()?;
        let entry = sessions
            .get_mut(session)
            .ok_or_else(|| error("请先刷新已打开窗口。"))?;
        if entry
            .target
            .as_ref()
            .is_some_and(|target| target.in_flight.is_some())
        {
            return Err(error("正在确认前一个窗口动作，请稍后更换窗口。"));
        }
        let (window, identity) = entry
            .choices
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(120))
            .and_then(|(_, choices)| choices.iter().find(|(window, _)| window.id == id))
            .cloned()
            .ok_or_else(|| error("窗口列表已变化，请重新选择。"))?;
        if entry
            .target
            .as_ref()
            .is_some_and(|target| target.binding.identity == identity && target.binding.alive())
        {
            return Ok(());
        }
        let binding = Binding::bind(window, identity)?;
        let window_id = binding.window.id.clone();
        entry.target = Some(Target::new(binding));
        let control = self.clone();
        let session = session.to_owned();
        // 即使预览已收起，仍要检测窗口关闭或最小化并撤销操作授权。
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let alive = control.target(&session, |target| {
                    Ok(target.binding.window.id == window_id
                        && !target.stopping
                        && (control.refresh_visibility(&session, target) || target.binding.alive()))
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        });
        Ok(())
    }

    pub fn revoke(
        &self,
        session: &str,
        revision: &str,
        stop: bool,
    ) -> Result<Option<DesktopTarget>, AppError> {
        {
            let mut sessions = self.sessions()?;
            let entry = sessions
                .get_mut(session)
                .ok_or_else(|| error("此会话没有选定窗口。"))?;
            let target = entry
                .target
                .as_mut()
                .ok_or_else(|| error("此会话没有选定窗口。"))?;
            if target.revision != revision {
                return Err(error("窗口控制状态已更新，请刷新。"));
            }
            target.handoff(false)?;
            if stop {
                target.stopping = true;
                target.close_preview();
                if target.in_flight.is_none() {
                    entry.target = None;
                }
            }
        }
        self.notify(session);
        self.state(session)
    }

    pub fn clear(&self, session: &str) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.remove(session);
        }
        self.notify(session);
    }

    pub fn clear_all(&self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            for (session, _) in sessions.drain() {
                self.notify(&session);
            }
        }
    }

    pub fn prune_archived(&self, store: &hanaloom_core::Store) {
        let Ok(all) = self.sessions() else {
            return;
        };
        let sessions = all.keys().cloned().collect::<Vec<_>>();
        drop(all);
        for session in sessions {
            if store.desktop_session_open(&session).is_err() {
                self.clear(&session);
            }
        }
    }

    pub fn release_external(&self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            for (id, session) in sessions.iter_mut() {
                if let Some(target) = &mut session.target
                    && matches!(target.owner, Some(Actor::External { .. }))
                {
                    let _ = target.handoff(false);
                    target.last_action = Some("已收回外部 MCP 的控制权".into());
                    self.notify(id);
                }
            }
        }
    }

    fn control(&self, session: &str, command: DesktopCommand) -> Result<(), AppError> {
        match command {
            DesktopCommand::State => return Ok(()),
            DesktopCommand::Select { id } => self.select(session, &id)?,
            DesktopCommand::GiveControl => self.target(session, |target| {
                if !self.prepared.load(Ordering::Acquire) {
                    return Err(error("请先准备 Windows-MCP 组件。"));
                }
                target.handoff(true)?;
                target.last_action = None;
                Ok(())
            })?,
            DesktopCommand::TakeControl => self.target(session, |target| target.handoff(false))?,
            DesktopCommand::Focus => {
                let binding = self.target(session, |target| {
                    if target.in_flight.is_some() {
                        return Err(error("正在确认上一个动作，请稍后切到原窗口。"));
                    }
                    if target.granted {
                        target.handoff(false)?;
                    }
                    Ok(target.binding.clone())
                })?;
                self.notify(session);
                return binding.focus();
            }
            DesktopCommand::Stop => {
                let revision = self.target(session, |target| Ok(target.revision.clone()))?;
                self.revoke(session, &revision, true)?;
                return Ok(());
            }
        }
        self.notify(session);
        Ok(())
    }

    pub async fn external_action(
        &self,
        session: String,
        revision: uuid::Uuid,
        request: uuid::Uuid,
        action: DesktopAction,
        access: (u64, u32),
    ) -> Result<DesktopReply, AppError> {
        let (epoch, pid) = access;
        self.action(
            session,
            revision.to_string(),
            Actor::External { pid, epoch },
            action,
            Some(request.to_string()),
        )
        .await
    }

    fn with_authority<T>(
        &self,
        session: &str,
        actor: &Actor,
        action: impl FnOnce(&Store) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let shared = self.app.state::<ApplicationState>();
        let store = shared.0.lock().map_err(|_| error("无法核对窗口权限。"))?;
        self.require_enabled()?;
        // 降低 MCP 权限也持有应用状态锁，收回当前操作者与认领窗口按同一顺序执行。
        let store = store.as_ref().map_err(Clone::clone)?;
        actor.with_authority(store, session, || action(store))
    }

    async fn action(
        &self,
        session: String,
        revision: String,
        actor: Actor,
        action: DesktopAction,
        request: Option<String>,
    ) -> Result<DesktopReply, AppError> {
        let control = self.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel = CancelOnDrop(cancelled.clone());
        let worker = tauri::async_runtime::spawn_blocking(move || {
            let check_cancel = || {
                if cancelled.load(Ordering::Acquire) {
                    return Err(error("本次窗口调用已结束。"));
                }
                Ok(())
            };
            let operation = new_id();
            let prepared = control.with_authority(&session, &actor, |store| {
                check_cancel()?;
                control.target(&session, |target| {
                    if !control.refresh_visibility(&session, target) {
                        return Err(error("目标窗口已关闭或最小化，请检查原窗口。"));
                    }
                    if !target.granted || target.revision != revision {
                        return Err(error("用户已接管或窗口授权已失效。"));
                    }
                    if let Some(id) = &request
                        && let Some(prior) = target
                            .records
                            .iter()
                            .find(|old| &old.id == id && old.actor == actor)
                    {
                        if prior.action != action {
                            return Err(AppError::new(
                                "request_reused",
                                "操作标识已用于另一窗口动作。",
                            ));
                        }
                        let prior = prior.result.clone().and_then(|data| {
                            let image = if matches!(action, DesktopAction::Capture) {
                                let id = data["observation"]
                                    .as_str()
                                    .ok_or_else(visual::refresh_frame)?;
                                let frame = target.frame_as(&actor, id)?;
                                frame.validate(&target.binding)?;
                                Some(frame.image())
                            } else {
                                None
                            };
                            Ok(DesktopReply { data, image })
                        });
                        return Ok(Err(prior));
                    }
                    if target.in_flight.is_some()
                        || target.owner.as_ref().is_some_and(|owner| owner != &actor)
                    {
                        return Err(error("另一位操作者正在使用此窗口。"));
                    }
                    let input = target.prepare_action(&actor, &action)?;
                    let receipt = request
                        .as_deref()
                        .map(|id| {
                            store.begin_external_control(
                                &session,
                                &revision,
                                id,
                                ControlSurface::Desktop,
                                action.label(),
                            )
                        })
                        .transpose()?;
                    target.observation = None;
                    target.in_flight = Some(operation.clone());
                    target.owner = Some(actor.clone());
                    Ok(Ok((target.binding.clone(), input, receipt)))
                })
            })?;
            let (binding, input, receipt) = match prepared {
                Ok(action) => action,
                Err(prior) => return prior,
            };
            control.notify(&session);
            if receipt.is_some() {
                crate::control_history::notify(&control.app, &session);
            }
            let dispatched = Cell::new(false);
            // 适配器定位控件后，由宿主再次核对权限、窗口实例和操作版本。
            let dispatch = |send: &dyn Fn() -> Result<(), AppError>| {
                control.with_authority(&session, &actor, |_| {
                    check_cancel()?;
                    control.target(&session, |target| {
                        if !target.granted
                            || target.revision != revision
                            || target.in_flight.as_ref() != Some(&operation)
                        {
                            return Err(error("用户已接管，未执行尚未发送的动作。"));
                        }
                        binding.validate()?;
                        send()
                    })
                })
            };
            let apply = |send: &dyn Fn() -> Result<(), AppError>| {
                dispatch(send)?;
                dispatched.set(true);
                Ok(())
            };
            let result = match input {
                PreparedAction::Controls(key) => adapter::perform(
                    &control.data,
                    &binding,
                    key.as_ref(),
                    &action,
                    dispatch,
                    apply,
                )
                .map(|(value, keys)| {
                    (
                        value,
                        action.observes().then_some(ObservationData::Controls(keys)),
                    )
                }),
                PreparedAction::Capture => (|| {
                    let frame = visual::Frame::capture(&binding)?;
                    // 用同一窗口的 UIA 接口排除可识别的密码控件，之后再发布画面。
                    adapter::perform(&control.data, &binding, None, &action, dispatch, apply)?;
                    frame.validate(&binding)?;
                    let (width, height) = frame.size();
                    Ok((
                        json!({"ok":true,"width":width,"height":height}),
                        Some(ObservationData::Frame(Arc::new(frame))),
                    ))
                })(),
                PreparedAction::Click(frame, x, y) => (|| {
                    frame.verify_pixels(&binding, x, y)?;
                    dispatch(&|| frame.click(&binding, x, y, &dispatched))?;
                    Ok((json!({"ok":true,"accepted":true}), None))
                })(),
            };
            // 观察正文是否可以返回，取决于最后的窗口版本核对。
            let applied = dispatched.get() && result.is_ok();
            let reply = control.target(&session, |target| {
                if target.in_flight.as_ref() != Some(&operation) {
                    return Err(error("窗口操作已经失效。"));
                }
                control.refresh_visibility(&session, target);
                let owns = target.revision == revision;
                target.last_action = Some(match &result {
                    Ok(_) => format!(
                        "{} · {}",
                        match &actor {
                            Actor::Member(_, name) => name.as_str(),
                            Actor::External { .. } => "外部 MCP",
                        },
                        action.label()
                    ),
                    Err(failure) => failure.message.clone(),
                });
                if owns && result.as_ref().is_err_and(|e| e.code == "desktop_dialog") {
                    target.handoff(false)?;
                }
                let (mut data, observation) = result?;
                let mut image = None;
                if let Some(observation) = observation {
                    check_cancel()?;
                    if target.revision != revision {
                        return Err(error("用户已接管，窗口观察已作废。"));
                    }
                    if let ObservationData::Frame(frame) = &observation {
                        frame.validate(&binding)?;
                        image = Some(frame.image());
                    }
                    let id = new_id();
                    data["observation"] = Value::String(id.clone());
                    target.observation = Some(Observation {
                        id,
                        actor: actor.clone(),
                        data: observation,
                    });
                }
                Ok(DesktopReply { data, image })
            });
            let reply = if let Some(receipt) = receipt {
                crate::control_history::settle(
                    &control.app,
                    &session,
                    receipt,
                    reply,
                    dispatched.get(),
                    applied,
                )
            } else {
                reply
            };
            if let Ok(mut sessions) = control.sessions()
                && let Some(entry) = sessions.get_mut(&session)
                && let Some(target) = entry.target.as_mut()
                && target.in_flight.as_ref() == Some(&operation)
            {
                target.in_flight = None;
                if target.stopping {
                    entry.target = None;
                } else if let Some(id) = request
                    && target.revision == revision
                {
                    // 观察正文仅供当次控制权内的同一客户端重读。
                    if target.records.len() == 64 {
                        target.records.pop_front();
                    }
                    target.records.push_back(Record {
                        id,
                        actor,
                        action,
                        result: reply
                            .as_ref()
                            .map(|reply| reply.data.clone())
                            .map_err(Clone::clone),
                    });
                }
            }
            control.notify(&session);
            reply
        });
        tokio::time::timeout(Duration::from_secs(4), worker)
            .await
            .map_err(|_| error("窗口操作超时，请核对原窗口后重新观察。"))?
            .map_err(|_| error("窗口操作中断，请检查当前窗口。"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hanaloom_core::{Command, ExternalMcpAccess, Mutation};

    #[test]
    fn desktop_dispatch_rejects_a_request_from_an_earlier_mcp_grant() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::open(&directory.path().join("hanaloom.db")).unwrap();
        let session = store
            .apply(Mutation {
                expected_revision: store.snapshot().unwrap().revision,
                command: Command::NewChat { project_id: None },
            })
            .unwrap()
            .chat_draft
            .unwrap()
            .id;
        store
            .set_external_mcp_access(ExternalMcpAccess::Collaborate)
            .unwrap();
        let epoch = store.external_collaboration_epoch(None).unwrap();
        let earlier = Actor::External { pid: 1, epoch };
        earlier.with_authority(&store, &session, || Ok(())).unwrap();
        let dispatch = |store: &Store| -> Result<(), AppError> {
            earlier.with_authority(store, &session, || panic!("旧请求不应到达窗口"))
        };

        store
            .set_external_mcp_access(ExternalMcpAccess::ReadOnly)
            .unwrap();
        assert_eq!(dispatch(&store).unwrap_err().code, "mcp_access");

        store
            .set_external_mcp_access(ExternalMcpAccess::Collaborate)
            .unwrap();
        assert_eq!(dispatch(&store).unwrap_err().code, "mcp_access");
        let epoch = store.external_collaboration_epoch(None).unwrap();
        let current = Actor::External { pid: 1, epoch };
        current.with_authority(&store, &session, || Ok(())).unwrap();
    }
}

impl DesktopHost for DesktopControl {
    fn lease(&self, session: &str) -> Option<String> {
        self.require_enabled().ok()?;
        self.target(session, |target| {
            Ok((self.refresh_visibility(session, target) && target.granted)
                .then(|| target.revision.clone()))
        })
        .ok()
        .flatten()
    }

    fn act(
        &self,
        session: String,
        lease: String,
        run: ChatRun,
        action: DesktopAction,
    ) -> Pin<Box<dyn Future<Output = Result<DesktopReply, AppError>> + Send + '_>> {
        Box::pin(async move {
            let full = run.member.permission == PermissionMode::Full;
            if !full && action.requires_full_permission() {
                return Err(error(
                    "当前成员可观察和滚动窗口。填写和激活控件需要完全权限。",
                ));
            }
            if matches!(
                action,
                DesktopAction::Capture | DesktopAction::ClickAt { .. }
            ) && !supports_visual_observation(&run)
            {
                return Err(error("当前模型未确认支持图片输入。"));
            }
            let mut reply = self
                .action(
                    session,
                    lease,
                    Actor::Member(run.id, run.member.name),
                    action,
                    None,
                )
                .await?;
            if !full && let Some(controls) = reply.data["controls"].as_array_mut() {
                for control in controls {
                    if let Some(actions) = control["actions"].as_array_mut() {
                        actions.retain(|action| action == "scroll");
                    }
                }
            }
            Ok(reply)
        })
    }

    fn validate_frame(
        &self,
        session: &str,
        lease: &str,
        run: &ChatRun,
        observation: &str,
    ) -> Result<(), AppError> {
        let actor = Actor::Member(run.id.clone(), run.member.name.clone());
        self.with_authority(session, &actor, |_| {
            self.target(session, |target| {
                if !self.refresh_visibility(session, target)
                    || !target.granted
                    || target.revision != lease
                {
                    return Err(error("用户已接管或窗口授权已失效。"));
                }
                target
                    .frame_as(&actor, observation)?
                    .validate(&target.binding)
            })
        })
    }

    fn release_run(&self, session: &str, lease: &str, run: &str) {
        if self
            .target(session, |target| {
                if target.revision == lease
                    && matches!(&target.owner, Some(Actor::Member(id, _)) if id == run)
                {
                    target.owner = None;
                    target.observation = None;
                    return Ok(true);
                }
                Ok(false)
            })
            .unwrap_or(false)
        {
            self.notify(session);
        }
    }
}

#[tauri::command]
pub async fn desktop_windows(
    state: State<'_, ApplicationState>,
    desktop: State<'_, DesktopControl>,
    session_id: String,
) -> Result<Vec<DesktopWindow>, AppError> {
    desktop.require_enabled()?;
    let session = with_store(&state, move |store| {
        store.active_desktop_session(&session_id)
    })
    .await?;
    let windows = tauri::async_runtime::spawn_blocking(native::windows)
        .await
        .map_err(|_| error("窗口列表读取中断。"))??;
    let shown = windows.iter().map(|(window, _)| window.clone()).collect();
    let mut sessions = desktop.sessions()?;
    desktop.require_enabled()?;
    sessions.retain(|id, entry| {
        id == &session
            || entry.target.is_some()
            || entry
                .choices
                .as_ref()
                .is_some_and(|(listed, _)| listed.elapsed() < Duration::from_secs(120))
    });
    sessions.entry(session).or_default().choices = Some((Instant::now(), windows));
    Ok(shown)
}

#[tauri::command]
pub async fn desktop_control(
    state: State<'_, ApplicationState>,
    desktop: State<'_, DesktopControl>,
    session_id: String,
    action: DesktopCommand,
) -> Result<DesktopState, AppError> {
    let desktop = desktop.inner().clone();
    with_store(&state, move |store| {
        if matches!(action, DesktopCommand::State) {
            return desktop.snapshot(store.root_session(&session_id)?);
        }
        desktop.require_enabled()?;
        let session_id = store.active_desktop_session(&session_id)?;
        desktop.control(&session_id, action)?;
        desktop.snapshot(session_id)
    })
    .await
}

#[tauri::command]
pub async fn desktop_prepare(
    state: State<'_, ApplicationState>,
    desktop: State<'_, DesktopControl>,
    session_id: String,
) -> Result<(), AppError> {
    let session = with_store(&state, move |store| {
        store.active_desktop_session(&session_id)
    })
    .await?;
    desktop.prepare().await?;
    desktop.notify(&session);
    Ok(())
}

#[tauri::command]
pub async fn desktop_preview(
    desktop: State<'_, DesktopControl>,
    session_id: String,
    window_id: String,
    generation: u64,
    enabled: bool,
    after: u32,
) -> Result<Response, AppError> {
    let mut frame = Vec::new();
    let binding = desktop.target(&session_id, |target| {
        if target.binding.window.id != window_id || generation < target.preview_request.0 {
            return Ok(None);
        }
        if !enabled {
            target.preview_request.0 = generation;
            target.close_preview();
            return Ok(None);
        }
        if !desktop.refresh_visibility(&session_id, target) || target.stopping {
            return Err(error("窗口已关闭或最小化，请检查原窗口。"));
        }
        if generation == target.preview_request.0 {
            if !target.preview_request.1 {
                return Ok(None);
            }
            if let Some(preview) = &target.preview {
                if !preview.connected() {
                    return Err(error("窗口预览已中断。"));
                }
                frame = preview.after(after);
            }
            return Ok(None);
        }
        target.preview = None;
        target.preview_request = (generation, true);
        Ok(Some(target.binding.clone()))
    });
    let binding = if enabled {
        binding?
    } else {
        return Ok(Response::new(frame));
    };
    let Some(binding) = binding else {
        return Ok(Response::new(frame));
    };
    let state = desktop.app.state::<ApplicationState>();
    let selected = session_id.clone();
    with_store(&state, move |store| store.active_desktop_session(&selected)).await?;
    let owner = binding.clone();
    let preview = tauri::async_runtime::spawn_blocking(move || Preview::start(owner))
        .await
        .map_err(|_| error("窗口预览启动失败。"))??;
    desktop.target(&session_id, |target| {
        if target.preview_request == (generation, true) && Arc::ptr_eq(&binding, &target.binding) {
            frame = preview.after(after);
            target.preview = Some(preview);
        }
        Ok(())
    })?;
    Ok(Response::new(frame))
}
