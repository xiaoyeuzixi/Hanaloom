//! 保存名单不会启动进程。只有用户选中的成员才会获得一次独立的启动请求。
use super::{ChatService, Launch, Notify};
use hanaloom_core::{AppError, ChatStart, ChatStarted, Member, ReviewGuard, RunOrigin, Session};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

impl ChatService {
    /// 一次点击对应整个会话。准备阶段不启动进程，全部登记完再并行恢复原成员。
    pub(super) fn retry_task(
        &self,
        input: ChatStart,
        origin: RunOrigin<'_>,
        notify: Notify,
    ) -> Result<ChatStarted, AppError> {
        let epoch = match origin {
            RunOrigin::User => None,
            RunOrigin::External {
                epoch, images: [], ..
            } => Some(epoch),
            _ => {
                return Err(AppError::new(
                    "retry_unavailable",
                    "重试会话时不能附带新消息或图片。",
                ));
            }
        };
        let members = self.with_store(|s| s.task_retry_members(&input, epoch))?;
        let mut launches = Vec::with_capacity(members.len());
        let mut models = Vec::with_capacity(members.len());
        for run in &members {
            let (personal, history) =
                self.with_store(|s| s.task_retry_input(run, input.expected_revision))?;
            let launch = self.prepare(
                &personal,
                RunOrigin::Selected {
                    task: run.root_session(),
                    round: run.root_run(),
                    epoch,
                },
                Some(&history),
            )?;
            models.push((
                run.id.clone(),
                launch.prepared.version.clone(),
                launch.prepared.resolved_model.clone(),
            ));
            launches.push(launch);
        }
        let (root, resumed) = {
            let mut jobs = self.jobs.lock().map_err(|_| super::jobs_error())?;
            if self.exiting.load(Ordering::Acquire) {
                return Err(super::available_tools::stopped());
            }
            let (root, runs) = self.with_store(|s| s.retry_task(&input, epoch, &models))?;
            if !root.created {
                return Ok(root);
            }
            let mut resumed = Vec::with_capacity(runs.len());
            for (run, launch) in runs.into_iter().zip(launches) {
                let cancel = Arc::new(AtomicBool::new(false));
                super::ActiveChat::register(&mut jobs, &run, cancel.clone(), epoch, false);
                let started = ChatStarted {
                    run,
                    snapshot: root.snapshot.clone(),
                    created: true,
                };
                resumed.push((started, cancel, Ok(launch)));
            }
            (root, resumed)
        };
        self.start_registered(&root, resumed, notify);
        Ok(root)
    }

    pub fn start_task(
        &self,
        id: &str,
        revision: u32,
        epoch: Option<u64>,
        changed: impl Fn(&str) + Send + Sync + 'static,
    ) -> Result<ChatStarted, AppError> {
        self.start_task_from(id, revision, epoch, None, Arc::new(changed))
    }

    pub(super) fn start_task_from(
        &self,
        id: &str,
        revision: u32,
        epoch: Option<u64>,
        caller: Option<&str>,
        notify: Notify,
    ) -> Result<ChatStarted, AppError> {
        let (input, selected, _) = self.with_store(|s| {
            if epoch.is_some() {
                s.external_collaboration_epoch(epoch)?;
            }
            s.task_input(id, revision)
        })?;
        let origin = RunOrigin::Task { epoch };
        if let Some(replay) = self.with_store(|s| s.replay_chat(&input, origin))? {
            return Ok(replay);
        }
        self.start_group(input, selected, origin, caller, notify)
    }

    pub(super) fn start_group(
        &self,
        input: ChatStart,
        selected: Vec<Member>,
        origin: RunOrigin<'_>,
        caller: Option<&str>,
        notify: Notify,
    ) -> Result<ChatStarted, AppError> {
        let epoch = match origin {
            RunOrigin::Task { epoch } | RunOrigin::Queued { epoch, .. } => epoch,
            RunOrigin::External { epoch, .. } => Some(epoch),
            _ => None,
        };
        let task = input.session.id.clone();
        let round = input.request_id.clone();
        let continuing = origin.is_message();
        let context = continuing
            .then(|| self.with_store(|s| s.discussion_context(&input)))
            .transpose()?;
        let main = self.prepare(&input, origin, context.as_deref());
        let selected_origin = RunOrigin::Selected {
            task: &task,
            round: &round,
            epoch,
        };
        let mut prepared = Vec::with_capacity(selected.len());
        for member in selected {
            let personal = continuing
                .then(|| self.with_store(|s| s.member_context(&input, &member.id)))
                .transpose()?;
            let child = ChatStart {
                session: Session {
                    id: Uuid::new_v4().to_string(),
                    title: member.name.clone(),
                    project_id: input.session.project_id.clone(),
                    members: vec![member],
                    archived: false,
                },
                text: input.text.clone(),
                request_id: Uuid::new_v4().to_string(),
                expected_revision: input.expected_revision,
                image_ids: input.image_ids.clone(),
                retry_of: None,
            };
            let launch = self.prepare(&child, selected_origin, personal.as_deref());
            prepared.push((child, launch));
        }
        // 不为没有真正开始的单人任务消耗启动凭据，用户修正配置后可以原地重试。
        if prepared.is_empty()
            && let Err(error) = &main
        {
            return Err(error.clone());
        }
        // 整次勾选与「全部停止」共用一把锁，避免停到一半又登记新成员。
        let mut jobs = self.jobs.lock().map_err(|_| super::jobs_error())?;
        if caller.is_some_and(|key| {
            jobs.get(key)
                .is_none_or(|job| job.cancel.load(std::sync::atomic::Ordering::Acquire))
        }) {
            return Err(super::available_tools::stopped());
        }
        let (root, cancel) = self.register(&mut jobs, input, origin, main.as_ref().ok())?;
        if !root.created {
            return Ok(root);
        }
        // 先登记，保证每位成员都能看到本次真实参与者。准备失败只结算该成员。
        let mut registered = Vec::new();
        for (mut input, launch) in prepared {
            input.expected_revision = root.snapshot.revision;
            match self.register(&mut jobs, input, selected_origin, launch.as_ref().ok()) {
                Ok((child, flag)) => registered.push((child, flag, launch)),
                Err(error) => {
                    drop(jobs);
                    // 授权、版本或并发在登记期间变化，不再使用过期配置启动进程。
                    for (child, _, _) in registered {
                        self.finish(&child.run, Err(error.clone()));
                    }
                    self.finish(&root.run, Err(error));
                    notify(root.run.root_session());
                    return Ok(root);
                }
            }
        }
        drop(jobs);
        registered.push((root.clone(), cancel, main));
        self.start_registered(&root, registered, notify);
        Ok(root)
    }

    fn start_registered(
        &self,
        root: &ChatStarted,
        registered: Vec<(ChatStarted, Arc<AtomicBool>, Result<Launch, AppError>)>,
        notify: Notify,
    ) {
        if root
            .snapshot
            .task(root.run.root_session())
            .is_some_and(|t| t.mode.reviews_plan())
            && let Err(error) = self.guard_review(root, notify.clone())
        {
            for (child, _, _) in registered {
                self.finish(&child.run, Err(error.clone()));
            }
            notify(root.run.root_session());
            return;
        }
        for (child, flag, launch) in registered {
            self.start_selected(&child, launch, flag, notify.clone());
        }
    }

    /// 一个讨论只保留一个低频超时检查，覆盖成员没有继续调用工具的情况。
    /// 只撤销本次复核持有的进程，不碰发起者、同会话的后续讨论或其他任务。
    fn guard_review(&self, root: &ChatStarted, notify: Notify) -> Result<(), AppError> {
        let service = self.clone();
        let id = root.run.id.clone();
        let session = root.run.session_id.clone();
        // 快速停止后重试仍用原运行号。上一批检查不能暂停刚刚恢复的讨论。
        let group = self
            .jobs
            .lock()
            .map_err(|_| super::jobs_error())?
            .values()
            .find(|job| job.root == id)
            .map(|job| job.team_cursors.clone())
            .ok_or_else(super::available_tools::stopped)?;
        std::thread::Builder::new()
            .name("hanaloom-review-timeout".into())
            .spawn(move || {
                let mut guard = ReviewGuard::new(Instant::now());
                loop {
                    std::thread::sleep(Duration::from_secs(5));
                    let Ok(jobs) = service.jobs.lock() else {
                        return;
                    };
                    if service.exiting.load(Ordering::Acquire)
                        || !jobs.values().any(|j| {
                            Arc::ptr_eq(&j.team_cursors, &group)
                                && !j.cancel.load(Ordering::Acquire)
                        })
                    {
                        return;
                    }
                    match service
                        .with_store(|s| s.pause_stalled_review(&id, &mut guard, Instant::now()))
                    {
                        Ok(true) => {
                            for job in jobs.values().filter(|j| j.root == id) {
                                job.cancel.store(true, Ordering::Release);
                                job.changes.send_replace(());
                            }
                            drop(jobs);
                            notify(&session);
                            return;
                        }
                        Ok(false) => (),
                        Err(error) => eprintln!("讨论状态检查失败（{}）。", error.code),
                    }
                }
            })
            .map_err(|_| AppError::new("review_guard", "无法启用讨论超时保护，请稍后重试。"))?;
        Ok(())
    }

    fn start_selected(
        &self,
        started: &ChatStarted,
        launch: Result<Launch, AppError>,
        cancel: Arc<AtomicBool>,
        notify: Notify,
    ) {
        match launch {
            Ok(launch) => self.spawn(started, launch, cancel, notify),
            Err(error) => {
                self.finish(&started.run, Err(error));
                notify(started.run.root_session());
            }
        }
    }
}
