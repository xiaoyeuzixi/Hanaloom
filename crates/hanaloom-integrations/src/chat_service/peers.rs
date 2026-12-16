//! 协作与保存只处理显式请求。没有预设成员、任务分解或自动轮询模型。
use super::{ChatService, Notify, available_tools::stopped, jobs_error, native_tools::tool};
use hanaloom_core::{
    AppError, ChatRun, ChatStart, ChatStatus, Member, PermissionMode, ReasoningEffort, RunOrigin,
    RuntimeKind, Session, Snapshot, TeamPresence, model_available, permits_child,
    permits_project_mode,
};
use serde_json::{Map, Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

/// 续改只有发起人在场时，群聊仍可记事，但没有队友会收到消息或回复。
pub(super) fn solo_roster(
    store: &hanaloom_core::Store,
    run: &ChatRun,
) -> Result<Option<Value>, AppError> {
    if run.team_continuation != Some(true) || store.team_presence(&run.id)?.len() != 1 {
        return Ok(None);
    }
    let roster = store.invitable_members(run, std::slice::from_ref(run))?;
    Ok((!roster.is_empty()).then(|| {
        let members = roster.iter().map(|m| json!({"memberId":m.id,"name":m.name})).collect::<Vec<_>>();
        json!({"recipients":0,"notJoined":members,"tool":"agent_start","only":["memberId","message"],
            "notice":"当前只有你在场。发言不会自动邀请原成员，暂无队友能收到或回复。"})
    }))
}

/// 群聊与私信各用自己的游标。制作时只有用户补充会让交付等待因群聊提前返回。
#[derive(Clone, Copy)]
pub(super) struct Updates<'a> {
    pub cursor: &'a AtomicU32,
    pub discussion: bool,
}

struct WaitWindow<'a> {
    inbox: u32,
    discussion: Updates<'a>,
    deadline: tokio::time::Instant,
}

pub(super) fn take_discussion(
    store: &mut hanaloom_core::Store,
    run: &ChatRun,
    updates: Updates<'_>,
) -> Result<Option<Value>, AppError> {
    let Updates { cursor, discussion } = updates;
    if !discussion && !store.has_member_feedback(run, cursor.load(Ordering::Acquire))? {
        return Ok(None);
    }
    loop {
        let mut posts = store.member_posts(run, cursor.load(Ordering::Acquire))?;
        let Some(next) = posts.last().map(|p| p.sequence) else {
            return Ok(None);
        };
        let more = posts.len() == 32;
        posts.retain(|p| p.run_id != run.id);
        if !posts.is_empty() {
            store.team_received(&run.id, &posts)?;
        }
        cursor.fetch_max(next, Ordering::Release);
        if posts.is_empty() {
            if more {
                continue;
            }
            return Ok(None);
        }
        return Ok(Some(json!({
            "discussion":posts,"more":more,"timedOut":false,"allCompleted":false,
            "hint":if discussion {"讨论有更新，等待提前返回。请根据新发言判断是否还需要等待最终交付。"} else {"用户已补充要求。请核对最新发言，more=true 时用 team_chat 继续读取。"}
        })));
    }
}

pub(super) fn catalog(single: bool) -> Vec<Value> {
    if single {
        return Vec::new();
    }
    let agent = json!({"type":"string","description":"本轮唯一成员名，或 agent_list 返回的 agent 实例标识。重名时使用实例标识"});
    let message = json!({"type":"string","minLength":1,"maxLength":20000});
    let after = json!({"type":"integer","minimum":0,"description":"只读此序号之后的收件箱消息"});
    vec![
        tool(
            "team_chat",
            "团队群聊。读新消息传 {}。等指定队友传 {\"waitFor\":\"成员名\",\"waitSeconds\":40}。发言传 message，发言时可用 to 点名、replyTo 引用。公开已有分工可传 roles。返回增量发言、私信与成员状态。",
            json!({
                "message":message,
                "roles":{"type":"object","description":"键为成员完整姓名或 agent 标识，值为职责说明，可用「角色｜事项」。可一次发布全组或只更新变动项，公开可见。","additionalProperties":{"type":"string","minLength":1,"maxLength":160}},
                "to":{"type":"string","description":"仅发言时用来点名成员，填姓名或 agent 标识。等待对方发言请用 waitFor。"},
                "waitFor":{"type":"string","description":"与 waitSeconds 一起使用，填等待的成员名或 agent 标识。"},
                "replyTo":{"type":"integer","minimum":1,"description":"可选。只填本次群聊 messages 中实际返回的 sequence，不是列表序号、私信或成员编号。不确定时省略。"},
                "after":{"type":"integer","minimum":0,"description":"默认从自己上次读到的位置继续，0 从头回看"},
                "waitSeconds":{"type":"integer","minimum":0,"maximum":120,"description":"等新发言，默认立即返回。等分工时可与 waitFor 一起使用，收到即返回"}
            }),
            &[],
        ),
        tool(
            "agent_list",
            "列出可用 CLI、自己及本次请求中的成员",
            json!({}),
            &[],
        ),
        tool(
            "agent_start",
            "按 memberId 邀请预设成员，或按 runtime 临时邀请并沿用发起方的服务和型号。两者选一",
            json!({
                "memberId":{"type":"string","description":"agent_list 中可邀请的名单成员 ID"},
                "runtime":{"type":"string","description":"agent_list 中的 runtime"},
                "name":{"type":"string","minLength":1,"maxLength":40,"description":"可选的显示名称"},
                "prompt":{"type":"string","maxLength":12000,"description":"可选的长期分工，随团队保存。本次具体要求放在 message"},
                "message":message,
                "permission":{"type":"string","enum":["readOnly","workspace","full"]}
            }),
            &["message"],
        ),
        tool(
            "agent_send",
            "给一名运行中的队友私信。仅传 agent 与 message，例如 {\"agent\":\"成员 2\",\"message\":\"请核对接口\"}。全体共享的内容用 team_chat 一次发布。",
            json!({"agent":agent,"message":message}),
            &["agent", "message"],
        ),
        tool(
            "agent_wake",
            "canWake=true 时可邀请队友从故障或未表态的讨论恢复。制作交付后，只有已取回其最新结果且 canFix=true 才可附 issue 请求定点修复。同一成员共 5 次，不可重启用户已停止的成员。",
            json!({"agent":agent,"issue":{"type":"string","minLength":1,"maxLength":20000,"description":"仅用于已核实的交付缺陷。合并说明位置、复现、实际与预期。普通唤醒必须省略。"}}),
            &["agent"],
        ),
        tool(
            "agent_read",
            "读取指定成员的公开结果，省略 agent 时读取私信。群聊发言用 team_chat 读取",
            json!({"agent":agent,"after":after}),
            &[],
        ),
        tool(
            "agent_wait",
            "等实际交付。agent 填一位成员名，agents 填姓名数组，all=true 等除自己外的所有成员。三者任选一，全部省略则等私信。用户补充、超时、私信或成员异常会返回。只读讨论中等人也可提前收到 discussion。等待群聊回复请用 team_chat。pending 是尚未交付的人。",
            json!({
                "agent":agent, "agents":{"type":"array","minItems":1,"maxItems":400,"uniqueItems":true,"items":agent},
                "all":{"type":"boolean","description":"等其余全员时只传 true，无需抄写名单或填写超时"},
                "after":after,"timeoutMs":{"type":"integer","minimum":0,"default":120000,"description":"省略即等 120 秒。0 立即查看，较长请求每次最多等 120 秒，回执会列出未完成项。"}
            }),
            &[],
        ),
        tool(
            "agent_stop",
            "仅停止自己直接邀请的成员",
            json!({"agent":agent}),
            &["agent"],
        ),
    ]
}

fn invalid() -> AppError {
    AppError::new(
        "agent_arguments",
        "协作参数无效，请检查实例标识、消息和工具定义。",
    )
}

fn summary(run: &ChatRun) -> Value {
    let mut value = json!({"agent":run.session_id,"run":run.id,"name":run.member.name,"runtime":run.member.runtime,"status":run.status,
        "model":run.resolved_model.as_ref().map(|m|m.model_id.as_str()).or_else(||selected_id(&run.member)),
        "permission":run.member.permission,"parentRun":run.peer.as_ref().and_then(|p|p.parent_run.as_deref())});
    if failed_peer(run) || run.wake_available() {
        value["detail"] = json!(run.message);
    }
    if !run.status.active() || run.wake_count.is_some() {
        value["canWake"] = json!(run.wake_available());
        value["wakeCount"] = json!(run.wake_count.unwrap_or_default());
        value["wakeLimit"] = json!(hanaloom_core::MAX_AGENT_WAKES);
    }
    value
}

fn wait_number(
    args: &Map<String, Value>,
    key: &str,
    default: u64,
    max: u64,
) -> Result<u64, AppError> {
    let Some(value) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(default);
    };
    value
        .as_u64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .map(|n| if key == "timeoutMs" { n.min(max) } else { n })
        .filter(|n| *n <= max)
        .ok_or_else(|| {
            AppError::new(
                "agent_wait_arguments",
                if key == "timeoutMs" {
                    "timeoutMs 请传非负整数毫秒，直接省略即可等待 120 秒。"
                } else {
                    "after 请使用收件箱返回的非负整数序号，或省略以读取新消息。"
                },
            )
        })
}

/// 兼容把数组和数字编码成 JSON 字符串的服务。只规范读操作，不推断收件人或执行动作。
fn normalize_wait(args: &mut Map<String, Value>) -> Result<bool, AppError> {
    args.retain(|_, v| !v.is_null());
    let all = match args.get("all") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) if s == "true" || s == "false" => s == "true",
        None => false,
        _ => {
            return Err(AppError::new(
                "agent_wait_arguments",
                "等待所有队友只需传 {\"all\":true}。",
            ));
        }
    };
    if usize::from(all)
        + usize::from(args.contains_key("agents"))
        + usize::from(args.contains_key("agent"))
        > 1
    {
        return Err(AppError::new(
            "agent_wait_arguments",
            "agent、agents 和 all=true 只能选择一个。等待其余全员请只传 {\"all\":true}。",
        ));
    }
    if let Some(value) = args.get_mut("agents") {
        let invalid_list = || {
            AppError::new(
                "agent_wait_arguments",
                "agents 应为非空姓名数组，如 {\"agents\":[\"成员 1\",\"成员 2\"]}。只等一人可传 agent，等其余全员用 all=true。",
            )
        };
        if let Some(raw) = value.as_str() {
            *value = serde_json::from_str(raw).map_err(|_| invalid_list())?;
        }
        if !value.as_array().is_some_and(|items| {
            (1..=400).contains(&items.len())
                && items
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
        }) {
            return Err(invalid_list());
        }
    }
    Ok(all)
}

fn failed_peer(run: &ChatRun) -> bool {
    run.peer.is_some() && matches!(run.status, ChatStatus::Failed | ChatStatus::Interrupted)
}

fn read_result(target: &ChatRun, output: Option<String>, expired: bool) -> Value {
    let mut result = summary(target);
    result["partial"] = json!(output.is_some() && target.status != ChatStatus::Completed);
    result["output"] = json!(output);
    if target.peer.is_some() {
        result["detail"] = json!(target.message);
    }
    result["timedOut"] = json!(expired && target.status.active());
    result
}

fn selected_id(member: &Member) -> Option<&str> {
    member
        .model
        .as_ref()
        .map(|m| m.model_id.as_str())
        .or_else(|| member.native_model.as_ref().map(|m| m.model_id.as_str()))
}

/// 仅共享发起者已选的服务和型号。原生账号与工具默认值没有跨 CLI 的可移植身份。
fn can_inherit(snapshot: &Snapshot, member: &Member, runtime: &str) -> bool {
    if let Some(selection) = &member.model {
        snapshot.providers.iter().any(|provider| {
            provider.id == selection.provider_id
                && model_available(snapshot, runtime, provider, &selection.model_id)
        })
    } else {
        member.runtime.0 == runtime
            && member
                .native_model
                .as_ref()
                .is_none_or(|m| m.runtime_id == runtime)
    }
}

fn choices(snapshot: &Snapshot, run: &ChatRun) -> Vec<Value> {
    snapshot
        .runnable_tools()
        .filter_map(|install| {
            let id = &install.runtime_id;
            if snapshot.disabled_runtimes.contains(id)
                || !crate::chat::supports(id)
                || snapshot
                    .tool_operations
                    .iter()
                    .any(|op| !op.finished && op.runtime_id == *id)
            {
                return None;
            }
            let permissions = [
                PermissionMode::ReadOnly,
                PermissionMode::Workspace,
                PermissionMode::Full,
            ]
            .into_iter()
            .filter(|p| {
                permits_child(&run.member.permission, p)
                    && permits_project_mode(id, p, !run.project_id.is_empty())
            })
            .collect::<Vec<_>>();
            if permissions.is_empty() || !can_inherit(snapshot, &run.member, id) {
                return None;
            }
            Some(
                json!({"runtime":id,"permissions":permissions,"model":selected_id(&run.member),
            "hanaloomTools":true}),
            )
        })
        .collect()
}

/// 部分客户端会回填名单信息。相同值和空占位不改变原成员，冲突时必须由调用方更正。
fn check_invitation(args: &Map<String, Value>, member: &Member) -> Result<(), AppError> {
    for (key, value) in args {
        let matches = match key.as_str() {
            "memberId" | "message" => true,
            "name" | "runtime" | "permission" | "prompt" if value.is_null() || value == "" => true,
            "name" => value == &member.name,
            "runtime" => value == &member.runtime.0,
            "permission" => *value == json!(member.permission),
            _ => false,
        };
        if !matches {
            return Err(AppError::new(
                "agent_arguments",
                "邀请原成员只需 memberId 和 message，不能同时修改成员配置。",
            ));
        }
    }
    Ok(())
}

fn member(
    snapshot: &Snapshot,
    run: &ChatRun,
    args: &Map<String, Value>,
) -> Result<Member, AppError> {
    let runtime = args
        .get("runtime")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    let requested = args
        .get("model")
        .map(|v| v.as_str().ok_or_else(invalid))
        .transpose()?;
    let permission = args
        .get("permission")
        .map(|p| serde_json::from_value(p.clone()).map_err(|_| invalid()))
        .transpose()?
        .unwrap_or_else(|| run.member.permission.clone());
    if !permits_child(&run.member.permission, &permission)
        || !permits_project_mode(runtime, &permission, !run.project_id.is_empty())
    {
        return Err(AppError::new(
            "agent_permission",
            "所选权限超出发起方的授权或 CLI 支持范围。",
        ));
    }
    if !choices(snapshot, run)
        .iter()
        .any(|c| c["runtime"] == runtime)
    {
        return Err(AppError::new(
            "agent_unavailable",
            "该 CLI 暂不可用，请通过 agent_list 查看当前可用配置。",
        ));
    }
    if requested.is_some() && requested != selected_id(&run.member) {
        return Err(AppError::new(
            "agent_model",
            "临时邀请的成员只能沿用当前服务和型号。",
        ));
    }
    let text = |key: &str| {
        args.get(key)
            .map(|value| value.as_str().map(str::trim).ok_or_else(invalid))
            .transpose()
    };
    Ok(Member {
        mcp_ids: run.member.mcp_ids.clone(),
        bindings: Vec::new(),
        id: Uuid::new_v4().to_string(),
        name: text("name")?.unwrap_or(runtime).into(),
        runtime: RuntimeKind(runtime.into()),
        prompt: text("prompt")?.unwrap_or_default().into(),
        reasoning: ReasoningEffort::OfficialDefault,
        permission,
        model: run.member.model.clone(),
        native_model: run.member.native_model.clone(),
    })
}

/// 锁只保护当前等待关系。HTTP 中断、取消或超时都会移除该边。
pub(super) struct Waiting<'a> {
    service: &'a ChatService,
    run: &'a ChatRun,
    notify: &'a Notify,
    inbox: bool,
}
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Ok(mut jobs) = self.service.jobs.lock()
            && let Some(job) = jobs.get_mut(&self.run.id)
        {
            if self.inbox {
                job.inbox_waits = job.inbox_waits.saturating_sub(1);
            } else {
                job.waiting_for.clear();
            }
        }
        (self.notify)(self.run.root_session());
    }
}

impl ChatService {
    fn wake_peer(
        &self,
        sender: &ChatRun,
        agent: &str,
        issue: Option<&str>,
        notify: Notify,
    ) -> Result<Value, AppError> {
        let epoch = self.caller_epoch(&sender.id)?;
        let (target, revision) = self.with_store(|s| {
            Ok((
                s.wake_target_for(&sender.id, agent, issue)?,
                s.dispatch_snapshot()?.revision,
            ))
        })?;
        let input = ChatStart {
            session: Session {
                id: target.session_id.clone(),
                title: target.member.name.clone(),
                project_id: target.project_id.clone(),
                members: vec![target.member.clone()],
                archived: false,
            },
            request_id: target.id.clone(),
            text: if let Some(issue) = issue {
                format!(
                    "[Hanaloom 交付复核] {} 针对上次交付提出了以下修复请求。请遵守用户要求和权限。群聊和私信从已读处继续。修正结果请通过最终答复交付。\n{}",
                    sender.member.name, issue
                )
            } else if target.status == ChatStatus::Completed {
                "[Hanaloom 继续审阅] 队友邀请你回到原讨论。你尚未对当前方案表态。可通过 team_chat 查看发言，用 team_plan 的 read 核对最新方案，亲自 agree 或 object。保持只读，不能代用户确认。".into()
            } else {
                format!(
                    "[Hanaloom 运行恢复] 你因上游故障或中断退出，现由同组成员唤醒。上次状态为 {}。请在原职责范围内继续。先核对现有文件、收件箱与团队进度，已有结果和已执行的操作不要重复。",
                    target.message
                )
            },
            expected_revision: revision,
            image_ids: vec![],
            retry_of: None,
        };
        let launch = self.prepare(
            &input,
            RunOrigin::Selected {
                task: target.root_session(),
                round: target.root_run(),
                epoch,
            },
            None,
        )?;
        if target.resolved_model.as_ref().is_some_and(|model| {
            model.model_id != launch.prepared.resolved_model.model_id
                || model.provider_id != launch.prepared.resolved_model.provider_id
        }) {
            return Err(AppError::new(
                "model_mismatch",
                "原模型已变化，不能唤醒该成员。",
            ));
        }
        // 与停止整组和普通启动共用登记锁。准备期间若队友已经停止，不再创建进程。
        let (started, cancel) = {
            let mut jobs = self.jobs.lock().map_err(|_| jobs_error())?;
            if self.exiting.load(Ordering::Acquire)
                || jobs
                    .get(&sender.id)
                    .is_none_or(|job| job.cancel.load(Ordering::Acquire))
            {
                return Err(stopped());
            }
            if jobs.contains_key(&target.id) {
                return Err(AppError::new(
                    "wake_busy",
                    "该成员正在运行或正在退出，请查看其状态。",
                ));
            }
            let receipt = issue.and_then(|_| jobs[&sender.id].cursors(&target.id).ok());
            let started = self.with_store(|s| {
                if epoch.is_some() {
                    s.external_collaboration_epoch(epoch)?;
                }
                let started = s.wake_agent_for(&sender.id, &target, revision, issue)?;
                // 本次反馈已随启动请求送达。仅当它是唯一未读私信时才前移，不能越过其他消息。
                if let Some(cursor) = &receipt
                    && let Ok(inbox) =
                        s.agent_inbox(&target.id, cursor.private.load(Ordering::Acquire))
                    && let [feedback] = inbox.as_slice()
                    && feedback.sender == sender.session_id
                    && Some(feedback.body.as_str()) == issue.map(str::trim)
                {
                    cursor
                        .private
                        .fetch_max(feedback.sequence, Ordering::Release);
                }
                Ok(started)
            })?;
            let cancel = Arc::new(AtomicBool::new(false));
            super::ActiveChat::register(
                &mut jobs,
                &started.run,
                cancel.clone(),
                epoch,
                issue.is_some(),
            );
            (started, cancel)
        };
        self.spawn(&started, launch, cancel, notify);
        self.team_changed(sender.root_run());
        Ok(summary(&started.run))
    }

    pub fn agent_flow(
        &self,
        root: &str,
        after: Option<u32>,
        before: Option<u32>,
    ) -> Result<hanaloom_core::AgentFlow, AppError> {
        let mut flow = self.with_store(|s| s.agent_flow(root, after, before))?;
        let jobs = self.jobs.lock().map_err(|_| jobs_error())?;
        for (id, job) in jobs
            .iter()
            .filter(|(_, job)| job.root == root && !job.cancel.load(Ordering::Acquire))
        {
            let mut add = |target_run| {
                flow.waiting.push(hanaloom_core::AgentWait {
                    run_id: id.clone(),
                    target_run,
                })
            };
            if job.inbox_waits > 0 {
                add(None);
            }
            for wait in &job.waiting_for {
                if jobs.contains_key(&wait.target) {
                    add(Some(wait.target.clone()));
                }
            }
        }
        Ok(flow)
    }

    /// 只向被等待者提示一次，双方仍能继续收发消息。等待结束后随原依赖一起释放。
    pub(super) fn take_delivery_waiters(&self, run: &ChatRun, from: Option<&str>) -> Vec<String> {
        let Ok(mut jobs) = self.jobs.lock() else {
            return Vec::new();
        };
        jobs.iter_mut()
            .filter_map(|(id, job)| {
                if job.root != run.root_run()
                    || from.is_some_and(|who| who != id)
                    || job.cancel.load(Ordering::Acquire)
                {
                    return None;
                }
                let wait = job
                    .waiting_for
                    .iter_mut()
                    .find(|w| w.target == run.id && !w.announced)?;
                wait.announced = true;
                Some(id.clone())
            })
            .collect()
    }

    pub(super) fn wait_edge<'a>(
        &'a self,
        run: &'a ChatRun,
        targets: &[String],
        notify: &'a Notify,
    ) -> Result<Waiting<'a>, AppError> {
        let id = run.id.as_str();
        let mut jobs = self.jobs.lock().map_err(|_| jobs_error())?;
        let mut pending = targets.iter().map(String::as_str).collect::<Vec<_>>();
        let mut seen = std::collections::HashSet::new();
        while let Some(key) = pending.pop() {
            if key == id {
                return Err(AppError::new(
                    "agent_cycle",
                    "对方正在直接或间接等待你的最终答复，本次等待已结束。群聊和私信不会交付结果。工作已完成可直接答复，仍有依赖请说明具体缺项。",
                ));
            }
            if seen.insert(key)
                && let Some(job) = jobs.get(key)
            {
                pending.extend(job.waiting_for.iter().map(|w| w.target.as_str()));
            }
        }
        let active = jobs.get_mut(id).ok_or_else(stopped)?;
        if !targets.is_empty() {
            if !active.waiting_for.is_empty() {
                return Err(AppError::new(
                    "agent_waiting",
                    "当前 Agent 已经在等待另一位成员。",
                ));
            }
            active.waiting_for = targets
                .iter()
                .map(|target| super::DeliveryWait {
                    target: target.clone(),
                    announced: false,
                })
                .collect();
            for target in targets {
                if let Some(peer) = jobs.get(target)
                    && peer.root == run.root_run()
                    && peer.changes.receiver_count() > 0
                {
                    peer.changes.send_replace(());
                }
            }
        } else {
            active.inbox_waits += 1;
        }
        drop(jobs);
        notify(run.root_session());
        Ok(Waiting {
            service: self,
            run,
            notify,
            inbox: targets.is_empty(),
        })
    }

    /// 批量等待不读取运行中的草稿，制作阶段只观察实际依赖。
    async fn wait_deliveries(
        &self,
        run: &ChatRun,
        args: &Map<String, Value>,
        cancel: &AtomicBool,
        notify: &Notify,
        window: WaitWindow<'_>,
    ) -> Result<Value, AppError> {
        let WaitWindow {
            inbox: after,
            discussion,
            deadline,
        } = window;
        let requested = args["agents"]
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= 400)
            .ok_or_else(invalid)?;
        let mut changes = self.team_changes(&run.id)?;
        let mut edge = None;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(stopped());
            }
            let expired = tokio::time::Instant::now() >= deadline;
            let (members, inbox) = self.with_store(|s| {
                Ok((
                    s.team_presence(run.root_run())?,
                    s.agent_inbox(&run.id, after)?,
                ))
            })?;
            let mut selected = Vec::with_capacity(requested.len());
            let mut ids = std::collections::HashSet::new();
            let identities = TeamPresence::by_identity(&members);
            for who in requested {
                let key = who.as_str().ok_or_else(invalid)?.trim();
                let member = identities
                    .get(key)
                    .ok_or_else(|| {
                        AppError::new(
                            "agent_unavailable",
                            "等待名单中有未加入本次任务的成员，请核对名称。",
                        )
                    })?
                    .ok_or_else(|| {
                        AppError::new("agent_ambiguous", "有重名成员，请使用 agent 标识。")
                    })?;
                if member.run_id == run.id || !ids.insert(&member.run_id) {
                    return Err(AppError::new(
                        "agent_cycle",
                        "等待名单不能包含自己或重复成员。",
                    ));
                }
                selected.push(member);
            }
            let pending = selected
                .iter()
                .filter(|m| m.status.active())
                .collect::<Vec<_>>();
            let failed = selected
                .iter()
                .any(|m| !m.status.active() && m.status != ChatStatus::Completed);
            if expired || pending.is_empty() || failed || !inbox.is_empty() {
                let limit = (24_000 / selected.len()).clamp(300, 2000);
                let results = self.with_store(|s| {
                    s.collect_deliveries(&run.id, &selected, |target, output, can_fix| {
                        let mut result =
                            json!({"name":target.member.name,"agent":target.session_id,"status":target.status});
                        if target.status == ChatStatus::Completed {
                            if let Some(answer) = output {
                                let mut chars = answer.chars();
                                result["output"] = json!(chars.by_ref().take(limit).collect::<String>());
                                if chars.next().is_some() {
                                    result["truncated"] = json!(true);
                                }
                                result["canFix"] = json!(can_fix);
                            } else {
                                result["detail"] = json!("成员已退出，本次未收到交付正文。");
                            }
                        } else {
                            result["detail"] = json!(target.message);
                            result["canWake"] = json!(target.wake_available());
                        }
                        result
                    })
                })?;
                let Some(results) = results else { continue };
                let pending = pending
                    .iter()
                    .map(|m| {
                        if identities
                            .get(m.name.as_str())
                            .copied()
                            .flatten()
                            .is_some_and(|t| t.run_id == m.run_id)
                        {
                            &m.name
                        } else {
                            &m.agent
                        }
                    })
                    .collect::<Vec<_>>();
                let delivered = results
                    .iter()
                    .all(|r| r["status"] == "completed" && r["output"].is_string());
                notify(run.root_session());
                return Ok(json!({"results":results,"pending":pending,"inbox":inbox,
                    "timedOut":expired && !pending.is_empty() && !failed && inbox.is_empty(),
                    "allCompleted":pending.is_empty() && delivered}));
            }
            if let Some(mut update) = self.with_store(|s| take_discussion(s, run, discussion))? {
                update["pending"] = json!(pending.iter().map(|m| &m.name).collect::<Vec<_>>());
                notify(run.root_session());
                return Ok(update);
            }
            if edge.is_none() {
                let targets = pending.iter().map(|m| m.run_id.clone()).collect::<Vec<_>>();
                edge = Some(self.wait_edge(run, &targets, notify)?);
            }
            let _ = tokio::time::timeout_at(deadline, changes.changed()).await;
        }
    }

    fn begin_peer(
        &self,
        run: &ChatRun,
        args: &Map<String, Value>,
        notify: Notify,
    ) -> Result<Value, AppError> {
        let snapshot = self.with_store(|s| s.dispatch_snapshot())?;
        let worker = if let Some(key) = args.get("memberId") {
            let member_id = key.as_str().ok_or_else(invalid)?;
            let worker = self
                .with_store(|s| s.team_roster(run))?
                .into_iter()
                .find(|m| m.id == member_id)
                .filter(|m| permits_child(&run.member.permission, &m.permission))
                .ok_or_else(invalid)?;
            check_invitation(args, &worker)?;
            worker
        } else {
            member(&snapshot, run, args)?
        };
        let input = ChatStart {
            session: Session {
                id: Uuid::new_v4().to_string(),
                title: worker.name.clone(),
                members: vec![worker],
                project_id: run.project_id.clone(),
                archived: false,
            },
            text: args
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(invalid)?
                .into(),
            request_id: Uuid::new_v4().to_string(),
            expected_revision: snapshot.revision,
            image_ids: Vec::new(),
            retry_of: None,
        };
        let started = self.launch(input, RunOrigin::Peer(&run.id), notify)?;
        self.team_changed(run.root_run());
        Ok(summary(&started.run))
    }

    pub(super) async fn peer_tool(
        &self,
        run: &ChatRun,
        name: &str,
        mut args: Map<String, Value>,
        discussion: Updates<'_>,
        cancel: Arc<AtomicBool>,
        notify: Notify,
    ) -> Result<Value, AppError> {
        if cancel.load(Ordering::Acquire) {
            return Err(stopped());
        }
        if name == "agent_wait" && normalize_wait(&mut args)? {
            let peers = self
                .with_store(|s| s.team_presence(run.root_run()))?
                .into_iter()
                .filter(|m| m.run_id != run.id)
                .map(|m| m.agent)
                .collect::<Vec<_>>();
            if peers.is_empty() {
                if let Some(info) = self.with_store(|s| solo_roster(s, run))? {
                    return Ok(info);
                }
                return Ok(
                    json!({"results":[],"pending":[],"inbox":[],"allCompleted":true,"timedOut":false}),
                );
            }
            args.insert("agents".into(), json!(peers));
        }
        let agent = args
            .get("agent")
            .filter(|v| !v.is_null())
            .map(|v| {
                v.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        AppError::new(
                            "agent_arguments",
                            "agent 需要一位成员的完整姓名或实例标识。等待多人请传 agents 数组。",
                        )
                    })
            })
            .transpose()?;
        match name {
            "agent_list"=>self.with_store(|s|{
                let runs=s.agent_runs(&run.id)?;
                let roles=s.team_roles(run.root_run())?;
                let snapshot=s.dispatch_snapshot()?;
                let roster = s.invitable_members(run, &runs)?.iter()
                    .map(|m| json!({"memberId":m.id,"name":m.name,"runtime":m.runtime,"permission":m.permission,"model":selected_id(m)})).collect::<Vec<_>>();
                let review=if runs.iter().any(|r|r.status==ChatStatus::Completed) {
                    s.member_plan(run)?
                } else {None};
                let agents=runs.iter().map(|target|{
                    let mut info=summary(target);
                    if let Some(role)=roles.get(&target.id){ info["role"]=json!(role); }
                    if review.as_ref().is_some_and(|plan|target.can_rejoin_review(plan)){
                        info["canWake"]=json!(true);
                    }
                    info
                }).collect::<Vec<_>>();
                let mut result=json!({"roster":roster,"self":run.session_id,"root":run.root_session(),"agents":agents,"available":choices(&snapshot,run)});
                if !roster.is_empty() {
                    result["rosterAction"]=json!({"status":"notJoined","tool":"agent_start","only":["memberId","message"],"createsMember":false});
                }
                Ok(result)
            }),
            "agent_send"=>{
                let id=agent.ok_or_else(invalid)?;
                let body=args.get("message").and_then(Value::as_str).ok_or_else(invalid)?;
                let sequence=self.with_store(|s|s.agent_send(&run.id,id,body))?;
                self.team_changed(run.root_run());
                notify(run.root_session());
                Ok(json!({"agent":id,"inboxSequence":sequence,"status":"deliveredToInbox"}))
            }
            "agent_start"=>{
                let service=self.clone();
                let run=run.clone();
                tokio::task::spawn_blocking(move||service.begin_peer(&run,&args,notify)).await.map_err(|_|jobs_error())?
            }
            "agent_wake"=>{
                let agent=agent.ok_or_else(invalid)?.to_owned();
                let issue=args.get("issue").filter(|v|!v.is_null()).map(|v| v.as_str().map(str::trim).map(str::to_owned).ok_or_else(invalid)).transpose()?;
                let service=self.clone();
                let run=run.clone();
                tokio::task::spawn_blocking(move||service.wake_peer(&run,&agent,issue.as_deref(),notify)).await.map_err(|_|jobs_error())?
            }
            "agent_stop"=>{
                let id=agent.ok_or_else(invalid)?;
                let target=self.with_store(|s|{
                    let t=s.agent_target(&run.id,id)?;
                    if !t.status.active() || !t.peer.as_ref().is_some_and(|link| link.parent_run.as_deref() == Some(&run.id)) {
                        return Err(AppError::new("agent_permission","只能停止自己直接邀请的成员。"));
                    }
                    Ok(t)
                })?;
                let stopped=self.cancel(&target.id)?;
                Ok(summary(&stopped))
            }
            "agent_read"|"agent_wait"=>{
                let after=wait_number(&args,"after",0,u64::from(u32::MAX))? as u32;
                let timeout=wait_number(&args,"timeoutMs",120_000,120_000)?;
                let wait=name=="agent_wait";
                let deadline=tokio::time::Instant::now()+Duration::from_millis(timeout);
                if args.contains_key("agents") {
                    if !wait || agent.is_some() { return Err(invalid()); }
                    return self.wait_deliveries(run,&args,&cancel,&notify,WaitWindow { inbox: after, discussion, deadline }).await;
                }
                let mut changes = self.team_changes(&run.id)?;
                let mut edge:Option<Waiting<'_>>=None;
                loop {
                    if cancel.load(Ordering::Acquire){return Err(stopped());}
                    let expired=wait && tokio::time::Instant::now()>=deadline;
                    if let Some(id)=agent {
                        let read = self.with_store(|s|s.read_agent(&run.id,id,wait.then_some(after),expired))?;
                        let target = read.target;
                        if !read.pending {
                            if target.status==ChatStatus::Completed && read.output.is_some() && target.session_id!=run.session_id {
                                notify(run.root_session());
                            }
                            let mut result = read_result(&target,read.output,expired);
                            if !read.inbox.is_empty(){result["inbox"]=json!(read.inbox);}
                            if target.status==ChatStatus::Completed {
                                result["canFix"]=json!(read.can_fix);
                            }
                            if read.can_rejoin {
                                result["canWake"]=json!(true);
                            }
                            return Ok(result);
                        }
                        if let Some(mut update)=self.with_store(|s|take_discussion(s,run,discussion))? {
                            update["pending"]=json!([target.member.name]);
                            notify(run.root_session());
                            return Ok(update);
                        }
                        if edge.is_none(){
                            edge=Some(self.wait_edge(run,std::slice::from_ref(&target.id),&notify)?);
                        }
                    }else {
                        let messages=self.with_store(|s|s.agent_inbox(&run.id,after))?;
                        if !wait || expired || !messages.is_empty(){
                            return Ok(json!({"messages":messages,"timedOut":expired && messages.is_empty()}));
                        }
                        let updates = Updates {discussion: false, ..discussion};
                        if let Some(update) = self.with_store(|s| take_discussion(s,run,updates))? {
                            notify(run.root_session());
                            return Ok(update);
                        }
                        if let Some(info) = self.with_store(|s| solo_roster(s,run))? {
                            return Ok(info);
                        }
                        if edge.is_none(){edge=Some(self.wait_edge(run,&[],&notify)?);}
                    }
                    let _ = tokio::time::timeout_at(deadline,changes.changed()).await;
                }
            }
            _=>Err(invalid()),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn rework_resumes_only_the_same_members_reads_while_a_peer_is_active() {
        use super::super::ActiveChat;
        let mut jobs = std::collections::HashMap::new();
        let mut worker = peer(ChatStatus::Running);
        let mut leader = worker.clone();
        leader.id = "root".into();
        leader.peer = None;
        let mut other = worker.clone();
        other.id = "review".into();
        let mut outside = leader.clone();
        outside.id = "outside".into();
        for r in [&leader, &worker, &other, &outside] {
            ActiveChat::register(&mut jobs, r, Arc::default(), None, false);
        }
        let cursors = jobs[&worker.id].cursors(&worker.id).unwrap();
        cursors.public.store(17, Ordering::Release);
        cursors.private.store(9, Ordering::Release);
        let positions = |job: &ActiveChat, id: &str| {
            let c = job.cursors(id).unwrap();
            (
                c.public.load(Ordering::Acquire),
                c.private.load(Ordering::Acquire),
            )
        };
        assert_eq!(positions(&jobs[&other.id], &other.id), (0, 0));
        assert_eq!(positions(&jobs[&outside.id], &worker.id), (0, 0));
        jobs.remove(&leader.id);
        jobs.remove(&worker.id);
        worker.wake_count = Some(1);
        ActiveChat::register(&mut jobs, &worker, Arc::default(), None, true);
        assert_eq!(positions(&jobs[&worker.id], &worker.id), (17, 9));
        jobs.remove(&worker.id);
        worker.wake_count = Some(2);
        ActiveChat::register(&mut jobs, &worker, Arc::default(), None, false);
        assert_eq!(positions(&jobs[&worker.id], &worker.id), (0, 0));
        let group = Arc::downgrade(&jobs[&worker.id].team_cursors);
        jobs.remove(&worker.id);
        jobs.remove(&other.id);
        assert!(group.upgrade().is_none());
    }

    pub(in super::super) fn test_team() -> (tempfile::TempDir, ChatService, ChatRun, ChatRun) {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = hanaloom_core::Store::open(&tmp.path().join("wait.db")).unwrap();
        let input = |name: &str, revision: u32| -> ChatStart {
            serde_json::from_value(json!({
                "requestId":Uuid::new_v4().to_string(),"expectedRevision":revision,"text":"讨论","imageIds":[],
                "session":{"id":Uuid::new_v4().to_string(),"title":"讨论","archived":false,"projectId":"",
                    "members":[{"id":Uuid::new_v4().to_string(),"name":name,"runtime":"codex","prompt":"",
                        "reasoning":"officialDefault","permission":"workspace"}]}
            })).unwrap()
        };
        let a = store.begin_chat(input("甲", 0), "cli".into()).unwrap().run;
        let b = store
            .start_run(
                input("乙", store.snapshot().unwrap().revision),
                "cli".into(),
                None,
                RunOrigin::Peer(&a.id),
            )
            .unwrap()
            .run;
        let service = ChatService::new(
            Arc::new(std::sync::Mutex::new(Ok(store))),
            Default::default(),
        );
        for r in [&a, &b] {
            super::super::ActiveChat::register(
                &mut service.jobs.lock().unwrap(),
                r,
                Arc::default(),
                None,
                false,
            );
        }
        (tmp, service, a, b)
    }

    #[tokio::test]
    async fn discussion_wait_reads_new_posts_once_without_completing_or_interrupting_production() {
        let (_tmp, service, a, b) = test_team();
        let cursor = AtomicU32::new(0);
        let wait = |args: Value, discussion| {
            service.peer_tool(
                &a,
                "agent_wait",
                args.as_object().unwrap().clone(),
                Updates {
                    cursor: &cursor,
                    discussion,
                },
                Arc::default(),
                Arc::new(|_| {}),
            )
        };
        let send = |run: &ChatRun| {
            let seq = service
                .with_store(|s| s.team_post(&run.id, "新意见", None, None))
                .unwrap();
            service.team_changed(a.root_run());
            seq
        };
        send(&a);
        let change = async {
            tokio::task::yield_now().await;
            send(&b)
        };
        let (reply, seq) = tokio::join!(wait(json!({"agent":"乙","timeoutMs":2000}), true), change);
        let reply = reply.unwrap();
        assert_eq!(reply["discussion"][0]["sequence"], seq);
        assert_eq!(reply["discussion"].as_array().unwrap().len(), 1);
        assert_eq!(reply["pending"], json!(["乙"]));
        assert_eq!(reply["allCompleted"], false);
        assert_eq!(cursor.load(Ordering::Acquire), seq);
        assert!(service.jobs.lock().unwrap()[&a.id].waiting_for.is_empty());
        let repeat = wait(json!({"all":true,"timeoutMs":5}), true).await.unwrap();
        assert_eq!(repeat["timedOut"], true);
        let next = send(&b);
        for (args, read) in [
            (json!({"agent":"乙","timeoutMs":5}), false),
            (json!({"all":true,"timeoutMs":5}), false),
            (json!({"timeoutMs":5}), true),
        ] {
            let value = wait(args, read).await.unwrap();
            assert_eq!(value["timedOut"], true);
            assert!(value.get("discussion").is_none());
        }
        let group = wait(json!({"all":true}), true).await.unwrap();
        assert_eq!(group["discussion"][0]["sequence"], next);
        assert_eq!(group["pending"], json!(["乙"]));
        assert_eq!(cursor.load(Ordering::Acquire), next);
    }

    #[test]
    fn wait_accepts_encoded_lists_optional_nulls_and_bounded_numbers() {
        let mut args = json!({"agents":"[\"界面\",\"美术\"]","agent":null,"all":"false","timeoutMs":"120000","after":" 0 "});
        let args = args.as_object_mut().unwrap();
        assert!(!normalize_wait(args).unwrap());
        assert_eq!(args["agents"], json!(["界面", "美术"]));
        assert!(!args.contains_key("agent"));
        assert_eq!(wait_number(args, "timeoutMs", 1, 120_000).unwrap(), 120_000);
        assert_eq!(wait_number(args, "after", 99, u32::MAX.into()).unwrap(), 0);
        for mut args in [
            json!({"all":true}),
            json!({"all":"true","agent":null,"agents":null}),
        ] {
            assert!(normalize_wait(args.as_object_mut().unwrap()).unwrap());
        }
        for mut args in [
            json!({"all":true,"agents":["甲"]}),
            json!({"agents":[]}),
            json!({"agents":[" "]}),
            json!({"agents":[1]}),
            json!({"agents":"甲"}),
            json!({"agent":"乙","agents":["甲"]}),
            json!({"all":1}),
        ] {
            assert_eq!(
                normalize_wait(args.as_object_mut().unwrap())
                    .unwrap_err()
                    .code,
                "agent_wait_arguments"
            );
        }
        for (timeout, expected) in [
            (json!(0), 0),
            (json!(120001), 120000),
            (json!("600000"), 120000),
        ] {
            let args = json!({"timeoutMs":timeout});
            assert_eq!(
                wait_number(args.as_object().unwrap(), "timeoutMs", 10, 120_000).unwrap(),
                expected
            );
        }
        let too_far = json!({"after":u64::from(u32::MAX)+1});
        assert!(wait_number(too_far.as_object().unwrap(), "after", 0, u32::MAX.into()).is_err());
        for timeout in [json!(-1), json!(1.2), json!("40s")] {
            let args = json!({"timeoutMs":timeout});
            assert!(
                wait_number(args.as_object().unwrap(), "timeoutMs", 10, 120_000)
                    .unwrap_err()
                    .message
                    .contains("timeoutMs")
            );
        }
    }

    #[test]
    fn a_delivery_wait_notifies_only_its_targets_once_and_expires_with_the_wait() {
        let service = ChatService::new(
            Arc::new(std::sync::Mutex::new(Err(invalid()))),
            Default::default(),
        );
        let [a, b, c, other] = ["甲", "乙", "丙", "外组"].map(|id| {
            let mut r = peer(ChatStatus::Running);
            r.id = id.into();
            if id == "外组" {
                r.peer = None;
            }
            service.jobs.lock().unwrap().insert(
                r.id.clone(),
                super::super::ActiveChat::new(&r, Arc::default()),
            );
            r
        });
        let notify: Notify = Arc::new(|_| {});
        let mut inbox = service.team_changes(&b.id).unwrap();
        let collecting = service.wait_edge(&b, &[], &notify).unwrap();
        assert!(service.take_delivery_waiters(&a, None).is_empty());
        let wait = service
            .wait_edge(&a, &[b.id.clone(), c.id.clone()], &notify)
            .unwrap();
        assert!(inbox.has_changed().unwrap());
        inbox.borrow_and_update();
        assert!(service.take_delivery_waiters(&b, Some(&c.id)).is_empty());
        assert_eq!(service.take_delivery_waiters(&b, Some(&a.id)), ["甲"]);
        assert!(service.take_delivery_waiters(&b, None).is_empty());
        assert_eq!(service.take_delivery_waiters(&c, None), ["甲"]);
        assert!(!inbox.has_changed().unwrap());
        drop((wait, collecting));
        let fresh = service
            .wait_edge(&a, std::slice::from_ref(&b.id), &notify)
            .unwrap();
        assert_eq!(service.take_delivery_waiters(&b, None), ["甲"]);
        drop(fresh);
        let withdrawn = service
            .wait_edge(&a, std::slice::from_ref(&b.id), &notify)
            .unwrap();
        drop(withdrawn);
        assert!(service.take_delivery_waiters(&b, None).is_empty());
        let _foreign = service
            .wait_edge(&other, std::slice::from_ref(&b.id), &notify)
            .unwrap();
        assert!(service.take_delivery_waiters(&b, None).is_empty());
        let _cancelled = service
            .wait_edge(&a, std::slice::from_ref(&b.id), &notify)
            .unwrap();
        service.jobs.lock().unwrap()[&a.id]
            .cancel
            .store(true, Ordering::Release);
        assert!(service.take_delivery_waiters(&b, None).is_empty());
    }

    #[test]
    fn waiting_for_colleagues_rejects_cycles_and_releases_edges() {
        let service = ChatService::new(
            Arc::new(std::sync::Mutex::new(Err(invalid()))),
            Default::default(),
        );
        let runs = ["甲", "乙", "丙"].map(|id| {
            let mut r = peer(ChatStatus::Running);
            r.id = id.into();
            service.jobs.lock().unwrap().insert(
                r.id.clone(),
                super::super::ActiveChat::new(&r, Arc::default()),
            );
            r
        });
        let notify: Notify = Arc::new(|_| {});
        let ab = service
            .wait_edge(&runs[0], &["乙".into()], &notify)
            .unwrap();
        let bc = service
            .wait_edge(&runs[1], &["丙".into()], &notify)
            .unwrap();
        for target in ["丙", "甲"] {
            assert_eq!(
                service
                    .wait_edge(&runs[2], &[target.into()], &notify)
                    .err()
                    .unwrap()
                    .code,
                "agent_cycle"
            );
        }
        drop(ab);
        let ca = service
            .wait_edge(&runs[2], &["甲".into()], &notify)
            .unwrap();
        drop((ca, bc));
        assert!(
            service
                .jobs
                .lock()
                .unwrap()
                .values()
                .all(|j| j.waiting_for.is_empty())
        );
    }

    fn peer(status: ChatStatus) -> ChatRun {
        serde_json::from_value(json!({
            "id":"attempt","sessionId":"worker","projectId":"project","runtimeVersion":"1",
            "member":{"id":"worker","name":"美术","runtime":"codex","prompt":"",
                "reasoning":"officialDefault","permission":"readOnly"},
            "peer":{"parentRun":"root","rootRun":"root",
                "rootSession":"main","request":"任务"},
            "status":status,"message":"输出被截断"
        }))
        .unwrap()
    }

    #[test]
    fn invitation_accepts_unchanged_roster_fields_but_never_overrides_a_member() {
        let worker = peer(ChatStatus::Completed).member;
        let mut request = json!({"memberId":"worker","message":"复核","name":"美术",
            "runtime":"codex","permission":"readOnly","prompt":null});
        assert!(check_invitation(request.as_object().unwrap(), &worker).is_ok());
        request["prompt"] = json!("");
        assert!(check_invitation(request.as_object().unwrap(), &worker).is_ok());
        for (key, value) in [
            ("name", "其他成员"),
            ("permission", "full"),
            ("runtime", "other"),
            ("prompt", "新的分工"),
            ("extra", ""),
        ] {
            let mut changed = request.clone();
            changed[key] = json!(value);
            let err = check_invitation(changed.as_object().unwrap(), &worker).unwrap_err();
            assert_eq!(err.code, "agent_arguments");
            assert!(err.message.contains("memberId") && err.message.contains("message"));
        }
    }

    #[test]
    fn failed_output_is_partial_even_if_read_after_deadline() {
        let failed = peer(ChatStatus::Failed);
        assert_eq!(summary(&failed)["detail"], "输出被截断");
        assert_eq!(summary(&failed)["canWake"], true);
        assert_eq!(summary(&peer(ChatStatus::Interrupted))["canWake"], true);
        for status in [
            ChatStatus::Cancelled,
            ChatStatus::Paused,
            ChatStatus::Cancelling,
        ] {
            assert_ne!(summary(&peer(status))["canWake"], true);
        }
        let result = read_result(&failed, Some("草稿".into()), true);
        assert_eq!(result["output"], "草稿");
        assert_eq!(result["partial"], true);
        assert_eq!(result["timedOut"], false);
        assert_eq!(read_result(&failed, None, false)["partial"], false);
        let completed = peer(ChatStatus::Completed);
        assert_eq!(
            read_result(&completed, Some("交付".into()), false)["partial"],
            false
        );
        let running = peer(ChatStatus::Running);
        assert_eq!(read_result(&running, None, true)["timedOut"], true);
    }
}
