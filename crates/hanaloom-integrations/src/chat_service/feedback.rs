//! 插话是用户输入。收件人由任务决定，后续分工仍由成员自己的工具调用决定。
use super::{ActiveChat, ChatService, Notify, available_tools::stopped, jobs_error};
use hanaloom_core::{AppError, ChatRun, ChatStart, ChatStarted, RunOrigin, Session};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) struct Resume {
    started: ChatStarted,
    text: Arc<str>,
    cancel: Arc<AtomicBool>,
    notify: Notify,
    epoch: Option<u64>,
}

impl ChatService {
    pub fn discussion_feedback(
        &self,
        session: &str,
        root: &str,
        request: &str,
        text: &str,
        external: Option<(u64, u32)>,
    ) -> Result<bool, AppError> {
        let mut jobs = self.jobs.lock().map_err(|_| jobs_error())?;
        if self.exiting.load(Ordering::Acquire) {
            return Err(stopped());
        }
        let group = jobs
            .get(root)
            .or_else(|| jobs.values().find(|j| j.root == root));
        let epoch = group.and_then(|job| job.external_epoch);
        let notify = group
            .and_then(|job| job.notify.clone())
            .unwrap_or_else(|| Arc::new(|_| {}));
        let text: Arc<str> = text.trim().into();
        let Some(delivery) = self.with_store(|s| {
            if epoch.is_some() {
                s.external_collaboration_epoch(epoch)?;
            }
            let delivery = s.accept_feedback(session, root, request, &text, external, true)?;
            if let Some(receipt) = &delivery {
                for id in &receipt.active {
                    if let Some(job) = jobs.get(id) {
                        job.feedback.push(receipt.sequence, text.clone());
                        job.changes.send_replace(());
                    }
                }
            }
            Ok(delivery)
        })?
        else {
            return Ok(false);
        };
        let mut resumes = Vec::new();
        for started in delivery.resumed {
            let cancel = Arc::new(AtomicBool::new(false));
            ActiveChat::register(&mut jobs, &started.run, cancel.clone(), epoch, true);
            resumes.push(Resume {
                started,
                text: text.clone(),
                cancel,
                epoch,
                notify: notify.clone(),
            });
        }
        drop(jobs);
        for resume in resumes {
            self.resume_input(resume);
        }
        Ok(true)
    }

    /// 最后一次工具返回与 CLI 正常退出之间也可能收到消息。只接续仍未投递的用户输入。
    pub(super) fn pending_input(
        &self,
        jobs: &mut HashMap<String, ActiveChat>,
        run: &ChatRun,
    ) -> Result<Option<Resume>, AppError> {
        let Some(job) = jobs.get_mut(&run.id) else {
            return Ok(None);
        };
        let Some((sequence, text)) = job.feedback.latest() else {
            return Ok(None);
        };
        if job.cancel.load(Ordering::Acquire) || self.exiting.load(Ordering::Acquire) {
            return Ok(None);
        }
        let notify = job.notify.clone().ok_or_else(stopped)?;
        let epoch = job.external_epoch;
        let started = self.with_store(|s| {
            if epoch.is_some() {
                s.external_collaboration_epoch(epoch)?;
            }
            s.resume_pending_feedback(&run.id, sequence)
        })?;
        job.cancel.store(true, Ordering::Release);
        job.changes.send_replace(());
        let cancel = Arc::new(AtomicBool::new(false));
        ActiveChat::register(jobs, &started.run, cancel.clone(), epoch, true);
        Ok(Some(Resume {
            started,
            text,
            cancel,
            notify,
            epoch,
        }))
    }

    pub(super) fn resume_input(&self, next: Resume) {
        let Resume {
            started,
            text,
            cancel,
            notify,
            epoch,
        } = next;
        let run = &started.run;
        let launch = (|| {
            if cancel.load(Ordering::Acquire) {
                return Err(stopped());
            }
            let history = self.with_store(|s| {
                s.team_context(
                    run.root_session(),
                    &run.project_id,
                    None,
                    &run.member.id,
                    run.resumed_at,
                )
            })?;
            let input = ChatStart {
                request_id: run.id.clone(),
                expected_revision: started.snapshot.revision,
                session: Session {
                    id: run.session_id.clone(),
                    title: run.member.name.clone(),
                    project_id: run.project_id.clone(),
                    members: vec![run.member.clone()],
                    archived: false,
                },
                text: text.to_string(),
                image_ids: vec![],
                retry_of: None,
            };
            let launch = self.prepare(
                &input,
                RunOrigin::Selected {
                    task: run.root_session(),
                    round: run.root_run(),
                    epoch,
                },
                Some(&history),
            )?;
            if run.resolved_model.as_ref().is_some_and(|m| {
                m.provider_id != launch.prepared.resolved_model.provider_id
                    || m.model_id != launch.prepared.resolved_model.model_id
            }) {
                return Err(AppError::new(
                    "model_mismatch",
                    "原模型已变化，无法接续该成员。",
                ));
            }
            Ok(launch)
        })();
        match launch {
            Ok(launch) => self.spawn(&started, launch, cancel, notify),
            Err(error) => {
                self.finish(run, Err(error));
                notify(run.root_session());
            }
        }
    }
}
