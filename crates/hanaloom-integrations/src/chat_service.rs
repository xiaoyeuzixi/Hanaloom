//! 所有入口共用一个原生运行服务。服务管理进程和回执，具体工作由 CLI 自己决定。
mod available_tools;
mod feedback;
mod native_tools;
mod peers;
mod research;
mod team_tools;
mod work;

use crate::{
    chat::{self, ChatOutput, PreparedChat},
    diagnostics::Diagnostics,
};
use hanaloom_core::{
    AppError, ChatPage, ChatRun, ChatStart, ChatStarted, ChatStatus, IncomingImage, PermissionMode,
    RunOrigin, Store, git_work::workspace::EditCapture,
};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

type SharedStore = Arc<Mutex<Result<Store, AppError>>>;
type AccountNotification = dyn Fn(Option<&str>) + Send + Sync;
type Notify = Arc<dyn Fn(&str) + Send + Sync>;

struct DeliveryWait {
    target: String,
    announced: bool,
}

#[derive(Clone, Default)]
struct MessageCursors {
    public: Arc<AtomicU32>,
    private: Arc<AtomicU32>,
}

struct ActiveChat {
    root: String,
    notify: Option<Notify>,
    feedback: chat::UserUpdates,
    external_epoch: Option<u64>,
    cancel: Arc<AtomicBool>,
    preview: Option<String>,
    project_check: Option<available_tools::ProjectCheck>,
    waiting_for: Vec<DeliveryWait>,
    inbox_waits: usize,
    changes: tokio::sync::watch::Sender<()>,
    team_cursors: Arc<Mutex<HashMap<String, MessageCursors>>>,
}

impl ActiveChat {
    fn new(run: &ChatRun, cancel: Arc<AtomicBool>) -> Self {
        Self {
            root: run.root_run().into(),
            notify: None,
            feedback: Default::default(),
            external_epoch: None,
            cancel,
            preview: None,
            project_check: None,
            waiting_for: Vec::new(),
            inbox_waits: 0,
            changes: tokio::sync::watch::channel(()).0,
            team_cursors: Arc::default(),
        }
    }

    /// 仅同组的活跃成员持有读进度。全组退出即释放，不保存消息正文。
    fn register(
        jobs: &mut HashMap<String, Self>,
        run: &ChatRun,
        cancel: Arc<AtomicBool>,
        epoch: Option<u64>,
        rework: bool,
    ) {
        let mut job = Self::new(run, cancel);
        job.external_epoch = epoch;
        if let Some(peer) = jobs
            .get(&job.root)
            .or_else(|| jobs.values().find(|j| j.root == job.root))
        {
            job.team_cursors = peer.team_cursors.clone();
        }
        // 故障恢复和再次审阅需要重建上下文。只有已交付后的定点返工从已读处接续。
        if !rework
            && run.wake_count.is_some()
            && let Ok(mut cursors) = job.team_cursors.lock()
        {
            cursors.remove(&run.id);
        }
        jobs.insert(run.id.clone(), job);
    }

    fn cursors(&self, id: &str) -> Result<MessageCursors, AppError> {
        let mut team = self.team_cursors.lock().map_err(|_| jobs_error())?;
        Ok(team.entry(id.to_owned()).or_default().clone())
    }
}

#[derive(Clone)]
pub struct ChatService {
    browser: Option<Arc<dyn crate::browser_tool::BrowserHost>>,
    desktop: Option<Arc<dyn crate::desktop_tool::DesktopHost>>,
    store: SharedStore,
    directory: PathBuf,
    diagnostics: Option<Arc<Diagnostics>>,
    jobs: Arc<Mutex<HashMap<String, ActiveChat>>>,
    state_changed: Arc<dyn Fn(u32) + Send + Sync>,
    exiting: Arc<AtomicBool>,
    preview_changed: Notify,
    workspace_changed: Notify,
    search_queue: Arc<research::SearchQueue>,
    pub(crate) account_checks: Arc<Mutex<HashMap<String, std::sync::Weak<Mutex<()>>>>>,
    pub(crate) accounts_changed: Arc<AccountNotification>,
}

struct Launch {
    prepared: PreparedChat,
    message: String,
    prompt: String,
    resources: Option<tempfile::TempDir>,
    project: Option<PathBuf>,
    account: Option<(String, crate::accounts::Source)>,
    mount: bool,
}

impl ChatService {
    pub fn new(store: SharedStore, directory: PathBuf) -> Self {
        Self {
            store,
            directory,
            browser: None,
            desktop: None,
            diagnostics: None,
            jobs: Arc::default(),
            exiting: Arc::default(),
            state_changed: Arc::new(|_| {}),
            preview_changed: Arc::new(|_| {}),
            workspace_changed: Arc::new(|_| {}),
            search_queue: Arc::default(),
            account_checks: Arc::default(),
            accounts_changed: Arc::new(|_| {}),
        }
    }

    pub fn with_diagnostics(mut self, diagnostics: Arc<Diagnostics>) -> Self {
        self.diagnostics = Some(diagnostics);
        self
    }
    pub fn with_state_notifications(
        mut self,
        notify: impl Fn(u32) + Send + Sync + 'static,
    ) -> Self {
        self.state_changed = Arc::new(notify);
        self
    }
    pub fn with_account_notifications(
        mut self,
        notify: impl Fn(Option<&str>) + Send + Sync + 'static,
    ) -> Self {
        self.accounts_changed = Arc::new(notify);
        self
    }
    pub fn with_preview_notifications(
        mut self,
        notify: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        self.preview_changed = Arc::new(notify);
        self
    }
    pub fn with_workspace_notifications(
        mut self,
        notify: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        self.workspace_changed = Arc::new(notify);
        self
    }
    pub fn with_browser(mut self, browser: Arc<dyn crate::browser_tool::BrowserHost>) -> Self {
        self.browser = Some(browser);
        self
    }
    pub fn with_desktop(mut self, desktop: Arc<dyn crate::desktop_tool::DesktopHost>) -> Self {
        self.desktop = Some(desktop);
        self
    }

    pub(crate) fn with_store<T>(
        &self,
        f: impl FnOnce(&mut Store) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut guard = self
            .store
            .lock()
            .map_err(|_| AppError::new("state", "会话服务不可用，请重启应用。"))?;
        f(guard.as_mut().map_err(|e| e.clone())?)
    }

    pub fn page(&self, session: &str, before: Option<u32>) -> Result<ChatPage, AppError> {
        self.with_store(|s| s.chat_page(session, before))
    }

    /// 先订阅再查库，避免刚读完状态、还没开始等待时漏掉一条交付。事件不携带内容或启动权限。
    fn team_changes(&self, id: &str) -> Result<tokio::sync::watch::Receiver<()>, AppError> {
        self.jobs
            .lock()
            .map_err(|_| jobs_error())?
            .get(id)
            .map(|job| job.changes.subscribe())
            .ok_or_else(available_tools::stopped)
    }

    fn team_changed(&self, root: &str) {
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs
                .values()
                .filter(|j| j.root == root && j.changes.receiver_count() > 0)
            {
                job.changes.send_replace(());
            }
        }
    }

    pub fn preview(&self, id: &str) -> Option<String> {
        self.jobs.lock().ok()?.get(id)?.preview.clone()
    }

    /// 授权来自真实发起者，沿邀请、唤醒和子任务传播，不接受模型参数指定。
    fn caller_epoch(&self, id: &str) -> Result<Option<u64>, AppError> {
        self.jobs
            .lock()
            .map_err(|_| jobs_error())?
            .get(id)
            .filter(|job| !job.cancel.load(Ordering::Acquire))
            .map(|job| job.external_epoch)
            .ok_or_else(available_tools::stopped)
    }

    pub fn start(
        &self,
        input: ChatStart,
        changed: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<ChatStarted, AppError> {
        self.launch(input, RunOrigin::User, Arc::new(changed))
    }

    pub fn start_external(
        &self,
        input: ChatStart,
        epoch: u64,
        images: &[IncomingImage],
        changed: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<ChatStarted, AppError> {
        self.with_store(|s| s.external_collaboration_epoch(Some(epoch)))?;
        self.launch(
            input,
            RunOrigin::External {
                author: "local-mcp",
                epoch,
                images,
            },
            Arc::new(changed),
        )
    }

    pub fn start_studio(
        &self,
        input: ChatStart,
        changed: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<ChatStarted, AppError> {
        self.launch(input, RunOrigin::Studio, Arc::new(changed))
    }

    fn prepare(
        &self,
        input: &ChatStart,
        origin: RunOrigin<'_>,
        discussion: Option<&str>,
    ) -> Result<Launch, AppError> {
        let [agent] = input.session.members.as_slice() else {
            return Err(AppError::new(
                "invalid_members",
                "请为本次会话选择一个 Agent。",
            ));
        };
        let (snapshot, skills, selected, history, prompt) = self.with_store(|store| {
            let snapshot = store.dispatch_snapshot()?;
            // 原成员接续时名额已在投递事务中登记。
            if !matches!(origin, RunOrigin::Selected { .. }) || store.chat_run(&input.request_id)?.is_none() {
                store.check_run_capacity(snapshot.max_concurrent_runs)?;
            }
            let mut history = if let Some(history) = discussion {
                history.to_owned()
            } else if input.retry_of.is_some() {
                store.retry_context(input, true)?
            } else {
                store.session_project_context(&input.session.id, &input.session.project_id)?
            };
            let (skills, resources) = if snapshot.desktop_tools.hanaloom_tools {
                (
                    store.member_skill_text(&snapshot, agent)?,
                    crate::extensions::skills::selected_resources(store, &snapshot, agent)?,
                )
            } else {
                (String::new(), vec![])
            };
            let parent = match origin {
                RunOrigin::Peer(id) => store.chat_run(id)?,
                _ => None,
            };
            let session_id = match origin {
                RunOrigin::Selected { task, .. } => task,
                _ => parent
                    .as_ref()
                    .map_or(input.session.id.as_str(), ChatRun::root_session),
            };
            let prompt = if let Some(task) = snapshot.task(session_id) {
                let mut prompt = hanaloom_core::resolve_prompt(agent, &task.preset, &task.prompts)?;
                if task.mode == hanaloom_core::TaskMode::Brainstorm {
                    prompt.push_str("\n【头脑风暴】按用户的要求独立构思，直接提交自己的创意。看不到其他成员的消息和答复，无需讨论、等待或汇总。");
                } else {
                    if task.host_id.as_ref() == Some(&agent.id) {
                        prompt.push_str("\n【主持人】默认只协调和汇总，具体职责以用户要求和本次设置为准。成员可直接沟通。你看不到队友的私人提示，协调前先核对公开分工和现有交付，避免反复改名、挪动或重复制作。");
                    }
                    if discussion.is_some() && input.retry_of.is_none() && task.mode.read_only() {
                        prompt.push_str("\n原团队根据用户最新意见继续讨论。当前只读，不能制作或代用户确认。");
                    }
                }
                if matches!(
                    origin,
                    RunOrigin::Task { .. } | RunOrigin::Selected { .. } | RunOrigin::Peer(_)
                ) && task.confirmed_production(&snapshot)
                {
                    prompt.push_str("\n【已确认制作】用户已确认当前方案，直接按方案制作。确认前的用户要求供核对原始条件，如有调整以确认的方案为准。");
                    if matches!(origin, RunOrigin::Task { .. } | RunOrigin::Selected { .. }) {
                        history.insert_str(0, &store.production_context(task, &input.session.project_id)?);
                    }
                }
                prompt
            } else {
                agent.prompt.clone()
            };
            Ok((snapshot, skills, resources, history, prompt))
        })?;
        if agent
            .native_model
            .as_ref()
            .is_some_and(|model| snapshot.accounts.disabled.contains(&model.profile_id))
        {
            return Err(AppError::new(
                "account_disabled",
                "所选账号已停用，请启用或另选账号。",
            ));
        }
        let mut routed = agent.clone();
        routed.prompt = prompt;
        let mut prepared = chat::prepare(
            &snapshot,
            &routed,
            &input.session.project_id,
            &self.directory,
        )?;
        if let Some(login) = routed
            .native_model
            .as_ref()
            .filter(|m| m.profile_id.starts_with("codex:login:"))
        {
            let quota = self.with_store(|s| s.account_quota(&login.profile_id))?;
            let model = quota
                .as_ref()
                .and_then(|q| q.models.iter().find(|m| m.id == login.model_id));
            prepared.resolved_model.preset = Some(hanaloom_core::RunModelPreset::native(
                &snapshot,
                &login.model_id,
                &hanaloom_core::ApiProtocol::OpenAiResponses,
                model.map(|m| &m.capabilities),
            ));
        }
        if !input.image_ids.is_empty() {
            prepared.check_images(&routed)?;
        }
        let message = if input.text.trim().is_empty() && !input.image_ids.is_empty() {
            "请查看本轮所附图片。"
        } else {
            &input.text
        };
        let text = if history.trim().is_empty() {
            message.to_owned()
        } else {
            format!("{history}\n[user]\n{message}")
        };
        let (prompt, resources) =
            crate::extensions::skills::prepare_prompt(&self.directory, &skills, &selected, &text)?;
        let project = snapshot
            .projects
            .iter()
            .find(|p| p.id == input.session.project_id)
            .map(|p| PathBuf::from(&p.path));
        let account = crate::accounts::run_source(&snapshot, &routed);
        // 团队工具属于任务本身。临时窗口和页面的授权单独在挂载时判断。
        let mount = snapshot.desktop_tools.hanaloom_tools;
        Ok(Launch {
            prepared,
            project,
            account,
            resources,
            prompt,
            message: input.text.clone(),
            mount,
        })
    }

    fn launch(
        &self,
        mut input: ChatStart,
        origin: RunOrigin<'_>,
        notify: Notify,
    ) -> Result<ChatStarted, AppError> {
        if input.retry_of.is_some() {
            if self.with_store(|s| Ok(s.dispatch_snapshot()?.task(&input.session.id).is_some()))? {
                return self.retry_task(input, origin, notify);
            }
            self.with_store(|s| s.prepare_chat_retry(&mut input, origin.author()))?;
        }
        if let Some(replay) = self.with_store(|s| s.replay_chat(&input, origin))? {
            return Ok(replay);
        }
        if origin.is_message()
            && let Some(members) = self.with_store(|s| s.discussion_members(&input))?
        {
            return self.start_group(input, members, origin, None, notify);
        }
        let history = if let RunOrigin::Peer(parent) = origin {
            self.with_store(|s| {
                let Some(run) = s.chat_run(parent)? else {
                    return Err(available_tools::stopped());
                };
                let member = &input.session.members[0].id;
                if run.root_run() == run.root_session()
                    || !s.team_roster(&run)?.iter().any(|m| &m.id == member)
                {
                    return Ok(None);
                }
                s.team_context(
                    run.root_session(),
                    &run.project_id,
                    Some(run.root_run()),
                    member,
                    None,
                )
                .map(Some)
            })?
        } else {
            None
        };
        let launch = self.prepare(&input, origin, history.as_deref())?;
        let (started, cancel) = {
            let mut jobs = self.jobs.lock().map_err(|_| jobs_error())?;
            self.register(&mut jobs, input, origin, Some(&launch))?
        };
        if started.created {
            self.spawn(&started, launch, cancel, notify);
        }
        Ok(started)
    }

    fn register(
        &self,
        jobs: &mut HashMap<String, ActiveChat>,
        input: ChatStart,
        origin: RunOrigin<'_>,
        launch: Option<&Launch>,
    ) -> Result<(ChatStarted, Arc<AtomicBool>), AppError> {
        let cancel = Arc::new(AtomicBool::new(false));
        if self.exiting.load(Ordering::Acquire)
            || origin
                .parent()
                .is_some_and(|p| jobs.get(p).is_none_or(|a| a.cancel.load(Ordering::Acquire)))
        {
            return Err(available_tools::stopped());
        }
        let external_epoch = match origin {
            RunOrigin::Task { epoch }
            | RunOrigin::Queued { epoch, .. }
            | RunOrigin::Selected { epoch, .. } => epoch,
            RunOrigin::External { epoch, .. } => Some(epoch),
            RunOrigin::Peer(parent) => jobs.get(parent).and_then(|j| j.external_epoch),
            RunOrigin::User | RunOrigin::Studio => None,
        };
        let started = self.with_store(|s| {
            if external_epoch.is_some() {
                s.external_collaboration_epoch(external_epoch)?;
            }
            s.start_run(
                input,
                launch
                    .map(|l| l.prepared.version.clone())
                    .unwrap_or_default(),
                launch.map(|l| l.prepared.resolved_model.clone()),
                origin,
            )
        })?;
        if started.created {
            ActiveChat::register(jobs, &started.run, cancel.clone(), external_epoch, false);
        }
        Ok((started, cancel))
    }

    fn spawn(
        &self,
        started: &ChatStarted,
        launch: Launch,
        cancel: Arc<AtomicBool>,
        notify: Notify,
    ) {
        let run = started.run.clone();
        let service = self.clone();
        let usage_id = run.id.clone();
        let wake = run.wake_count;
        let resumed = run.resumed_at;
        let retry = run.session_retry_count();
        if let Ok(mut jobs) = self.jobs.lock()
            && let Some(job) = jobs.get_mut(&run.id)
        {
            job.notify = Some(notify.clone());
            launch.prepared.bind_user_updates(job.feedback.clone());
        }
        launch.prepared.bind_cancel(cancel.clone());
        launch.prepared.bind_usage(move |sample, report| {
            service.with_store(|s| match (resumed, wake) {
                (input, wake) if retry != 0 => s.record_usage(
                    &usage_id,
                    &format!(
                        "retry-{retry}-{}-{}:{sample}",
                        input.unwrap_or_default(),
                        wake.unwrap_or_default()
                    ),
                    report,
                ),
                (Some(id), n) => s.record_usage(
                    &usage_id,
                    &format!("input-{id}-{}:{sample}", n.unwrap_or_default()),
                    report,
                ),
                (None, Some(n)) => s.record_usage(&usage_id, &format!("wake-{n}:{sample}"), report),
                _ => s.record_usage(&usage_id, sample, report),
            })
        });
        notify(run.root_session());
        let service = self.clone();
        let callback = notify.clone();
        let spawned = std::thread::Builder::new()
            .name("hanaloom-agent".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    service.execute(&run, launch, &cancel, &callback)
                }))
                .unwrap_or_else(|_| {
                    Err(AppError::new(
                        "worker",
                        "Agent 进程异常中断，已收到的内容保留。",
                    ))
                });
                service.finish(&run, result);
                callback(run.root_session());
            });
        if spawned.is_err() {
            self.finish(
                &started.run,
                Err(AppError::new(
                    "spawn_failed",
                    "无法创建会话进程，请稍后重试。",
                )),
            );
            notify(started.run.root_session());
        }
    }

    fn execute(
        &self,
        run: &ChatRun,
        launch: Launch,
        cancel: &Arc<AtomicBool>,
        notify: &Notify,
    ) -> Result<(), AppError> {
        let Launch {
            mut prepared,
            project,
            prompt,
            message,
            account,
            resources: _resources,
            mount,
        } = launch;
        if cancel.load(Ordering::Acquire) {
            return Err(available_tools::stopped());
        }
        let epoch = self.caller_epoch(&run.id)?;
        if epoch.is_some() {
            self.with_store(|s| s.external_collaboration_epoch(epoch))?;
        }
        let mut prompt = prompt;
        if mount && message.contains(":P") {
            let budget = (256 * 1024usize)
                .saturating_sub(prompt.len())
                .min(64 * 1024);
            prompt.push_str(&self.with_store(|s| s.paragraph_context(run, &message, budget))?);
        }
        let images = self.with_store(|s| {
            run.images
                .iter()
                .map(|i| s.chat_image_data(&run.id, &i.id))
                .collect::<Result<Vec<_>, _>>()
        })?;
        let capture = project
            .as_deref()
            .filter(|_| run.member.permission != PermissionMode::ReadOnly)
            .and_then(|root| match EditCapture::start(root) {
                Ok(capture) => Some(capture),
                Err(e) => {
                    let _ = self.with_store(|s| s.record_tool_step(&run.id, &e.message));
                    None
                }
            });
        let mut reported = BTreeSet::new();
        #[cfg(windows)]
        prepared.prepare_workspace(cancel)?;
        let tools = if mount {
            let guard =
                self.attach_tools(&mut prepared, run, cancel.clone(), notify.clone(), epoch)?;
            prompt.insert_str(0, &guard.guide);
            Some(guard)
        } else {
            None
        };
        let result = prepared.execute_with_images(&prompt, &images, cancel, true, |event| {
            if self.output(run, event, &mut reported)? {
                notify(run.root_session());
            }
            Ok(())
        });
        drop(tools);
        if let Some(mut capture) = capture {
            let saved = capture.finish(&reported).and_then(|edits| {
                if !edits.is_empty() {
                    self.with_store(|s| s.record_file_edits(&run.id, &capture, &edits))?;
                    (self.workspace_changed)(run.root_session());
                }
                Ok(())
            });
            if let Err(e) = saved {
                let _ = self.with_store(|s| {
                    s.record_tool_step(&run.id, &format!("文件差异未能完整保存 · {}", e.message))
                });
            }
        }
        if let Err(e) = &result
            && e.code == "account_empty"
            && let Some((id, source)) = &account
        {
            let _ = self.mark_exhausted(id, source);
            let message = if matches!(source, crate::accounts::Source::Api(_)) {
                "模型服务报告余额不足，请在「模型服务」查看此连接。"
            } else {
                "账号额度已用尽，请在「账号与额度」中选择可用账号。"
            };
            return Err(AppError::new("account_empty", message));
        }
        result
    }

    fn output(
        &self,
        run: &ChatRun,
        event: ChatOutput,
        reported: &mut BTreeSet<String>,
    ) -> Result<bool, AppError> {
        let id = &run.id;
        match event {
            ChatOutput::EditedPath(path) => {
                reported.insert(path);
                Ok(false)
            }
            ChatOutput::Preview(text) => {
                let updated = {
                    let mut jobs = self.jobs.lock().map_err(|_| jobs_error())?;
                    let Some(active) = jobs.get_mut(id) else {
                        return Ok(false);
                    };
                    let next = (!text.is_empty()).then_some(text);
                    if active.cancel.load(Ordering::Acquire) || active.preview == next {
                        false
                    } else {
                        active.preview = next;
                        true
                    }
                };
                if updated {
                    (self.preview_changed)(id);
                }
                Ok(false)
            }
            ChatOutput::Reply(text) => {
                let saved = self.with_store(|s| s.append_chat(id, &text))?;
                if saved
                    && let Ok(mut jobs) = self.jobs.lock()
                    && let Some(active) = jobs.get_mut(id)
                {
                    active.preview = None;
                }
                if saved {
                    (self.preview_changed)(id);
                }
                Ok(saved)
            }
            ChatOutput::Tool(label) => self.with_store(|s| s.chat_tool_progress(id, &label)),
            ChatOutput::Step(step) => self.with_store(|s| s.chat_activity(id, &step)),
            ChatOutput::PublicSummary(text) => {
                self.with_store(|s| s.record_public_summary(id, &text).map(|_| true))
            }
            ChatOutput::Activity(message) => self.with_store(|s| s.chat_progress(id, message)),
        }
    }

    fn finish(&self, run: &ChatRun, mut result: Result<(), AppError>) {
        // 结算、用户插话和停止共用登记锁，防止最后一次读取与退出之间漏掉用户消息。
        let (finished, notify) = loop {
            let Ok(mut jobs) = self.jobs.lock() else {
                return;
            };
            if result.is_ok() {
                match self.pending_input(&mut jobs, run) {
                    Ok(Some(next)) => {
                        drop(jobs);
                        self.resume_input(next);
                        return;
                    }
                    Ok(None) => (),
                    Err(error) => result = Err(error),
                }
            }
            let (status, message) = match &result {
                Ok(()) => (ChatStatus::Completed, "本轮已完成。"),
                Err(e) if e.code == "cancelled" => (ChatStatus::Cancelled, e.message.as_str()),
                Err(e) => (ChatStatus::Failed, e.message.as_str()),
            };
            let preview = jobs.get(&run.id).and_then(|job| job.preview.as_deref());
            let saved = self.with_store(|s| {
                s.finish_chat_with_preview(&run.id, status, message, preview, result.as_ref().err())
            });
            if matches!(&saved,Err(e) if e.code=="storage_busy") {
                // 释放登记锁，让停止、其他团队以及重试前到达的用户补充都能正常处理。
                drop(jobs);
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            let mut notify = None;
            if let Some(job) = jobs.remove(&run.id) {
                job.cancel.store(true, Ordering::Release);
                job.changes.send_replace(());
                if saved
                    .as_ref()
                    .is_ok_and(|r| r.status == ChatStatus::Completed)
                    && !jobs.values().any(|j| j.root == job.root)
                {
                    notify = job.notify;
                }
            }
            break (saved, notify);
        };
        if let Some(log) = &self.diagnostics {
            log.agent_finished(
                &run.member.runtime.0,
                finished
                    .as_ref()
                    .map_or(ChatStatus::Failed, |r| r.status.clone()),
                result.as_ref().err().map(|e| e.code.as_str()),
            );
        }
        if let Err(error) = &finished {
            eprintln!("运行结果保存失败（{}）。", error.code);
        }
        self.team_changed(run.root_run());
        if finished.is_ok()
            && let Ok(Some(path)) = self.with_store(|s| s.studio_capture_path(&run.project_id))
        {
            if let Err(error) =
                Store::studio_capture(&path, run.root_session(), &run.project_id, run.root_run())
            {
                eprintln!("项目快照未保存（{}）。", error.code);
            }
            (self.workspace_changed)(run.root_session());
        }
        if let Some(notify) = notify {
            self.flush_queue(run.root_session(), run.root_run(), notify);
        }
    }

    pub fn cancel(&self, id: &str) -> Result<ChatRun, AppError> {
        self.stop(id, None, false)
    }

    pub fn cancel_group(&self, id: &str) -> Result<ChatRun, AppError> {
        self.stop(id, None, true)
    }

    pub fn cancel_external(
        &self,
        session: &str,
        id: &str,
        epoch: u64,
        group: bool,
    ) -> Result<ChatRun, AppError> {
        self.stop(id, Some((session, epoch)), group)
    }

    fn stop(&self, id: &str, scope: Option<(&str, u64)>, group: bool) -> Result<ChatRun, AppError> {
        let jobs = self.jobs.lock().map_err(|_| jobs_error())?;
        self.with_store(|s| {
            if let Some((session, epoch)) = scope {
                s.external_collaboration_epoch(Some(epoch))?;
                if s.chat_run(id)?.is_none_or(|r| r.root_session() != session) {
                    return Err(AppError::new("mcp_access", "此运行不属于指定会话。"));
                }
            }
            let stop = |store: &mut Store, key: &str| {
                let run = store.cancel_chat(key)?;
                if let Some(job) = jobs.get(key) {
                    job.cancel.store(true, Ordering::Release);
                    job.changes.send_replace(());
                }
                Ok::<_, AppError>(run)
            };
            if group {
                let root = s
                    .chat_run(id)?
                    .ok_or_else(|| AppError::new("run_missing", "运行不存在。"))?;
                // 本地用户停止整组时同时撤销这一次发起请求，避免正等待结果的发起者再建替代任务。
                // 不沿着会话找后续对话，也不把外部调用者的权限延伸到另一个会话。
                if scope.is_none() {
                    let state = s.dispatch_snapshot()?;
                    if let Some(source) = state
                        .task(root.root_run())
                        .and_then(|task| task.source.as_ref())
                        && let Some(origin) = s.chat_run(&source.run_id)?
                        && origin.session_id == source.session_id
                        && origin.status == ChatStatus::Running
                    {
                        stop(s, &origin.id)?;
                    }
                }
                for peer in s.active_peers(root.root_run())? {
                    stop(s, &peer)?;
                }
                return stop(s, root.root_run());
            }
            stop(s, id)
        })
    }

    pub fn signal_exit(&self) {
        self.exiting.store(true, Ordering::Release);
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.values() {
                job.cancel.store(true, Ordering::Release);
                job.changes.send_replace(());
            }
        }
    }
}

fn jobs_error() -> AppError {
    AppError::new("jobs", "无法访问本轮 Agent 进程。")
}
