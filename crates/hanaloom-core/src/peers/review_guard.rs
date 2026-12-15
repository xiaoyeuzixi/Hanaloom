//! 讨论方案和讨论后制作共用停滞保护。不会分派工作、代投票或启动成员。
use crate::{
    AppError, ChatRun, ChatStatus, MAX_AGENT_WAKES, Store, TeamPlan,
    chat::{run_from_row, save_run},
};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const RECOVERY: Duration = Duration::from_secs(90);
const STALLED: Duration = Duration::from_secs(5 * 60);

pub struct ReviewGuard {
    progress: Instant,
    // 只比较本次要求下取得过的进展，不能靠重复发言、改写、撤回再认可来无限续时。
    best: [usize; 4],
    objected: HashSet<String>,
    resolved: HashSet<String>,
    feedback: Option<u32>,
    missing: HashMap<String, (u8, Instant)>,
    unanimous_since: Option<Instant>,
}

impl ReviewGuard {
    pub fn new(now: Instant) -> Self {
        Self {
            progress: now,
            best: [0; 4],
            objected: HashSet::new(),
            resolved: HashSet::new(),
            feedback: None,
            missing: HashMap::new(),
            unanimous_since: None,
        }
    }

    fn reason(
        &mut self,
        now: Instant,
        plan: &TeamPlan,
        runs: &[ChatRun],
        feedback: Option<u32>,
        contributors: usize,
    ) -> Option<String> {
        if self.feedback != feedback {
            self.progress = now;
            self.best = [0; 4];
            self.objected.clear();
            self.resolved.clear();
            self.feedback = feedback;
            self.unanimous_since = None;
        }
        let members = &plan.members;
        let counts = [
            contributors,
            members.iter().filter(|m| m.read).count(),
            members
                .iter()
                .filter(|m| m.agreed || m.objection.is_some())
                .count(),
            members.iter().filter(|m| m.agreed).count(),
        ];
        for (best, current) in self.best.iter_mut().zip(counts) {
            if current > *best {
                *best = current;
                self.progress = now;
            }
        }
        for m in members {
            if m.objection.is_some() {
                self.objected.insert(m.run_id.clone());
            } else if m.agreed
                && self.objected.contains(&m.run_id)
                && self.resolved.insert(m.run_id.clone())
            {
                self.progress = now;
            }
        }
        // 多人同时离开各自计时。新的用户意见或另一人的重连不能掩盖已超时的成员。
        for run in runs {
            let name = &run.member.name;
            if run.wake_available() || run.can_rejoin_review(plan) {
                let count = run.wake_count.unwrap_or_default();
                let attempt = self.missing.entry(run.id.clone()).or_insert((count, now));
                if attempt.0 != count {
                    *attempt = (count, now);
                }
                if now.duration_since(attempt.1) >= RECOVERY {
                    let state = if run.status == ChatStatus::Completed {
                        "尚未表态便离开"
                    } else {
                        "连接中断"
                    };
                    return Some(format!("{name}{state}，90 秒内未能重新加入。"));
                }
                continue;
            }
            if self.missing.remove(&run.id).is_some() && run.status == ChatStatus::Running {
                self.progress = now;
            }
            if run.status == ChatStatus::Cancelled {
                return Some(format!("{name} 已停止，无法完成全员复核。"));
            }
            let left = run.status == ChatStatus::Completed
                && plan
                    .members
                    .iter()
                    .any(|m| m.run_id == run.id && !m.agreed && m.objection.is_none());
            if left || matches!(run.status, ChatStatus::Failed | ChatStatus::Interrupted) {
                return Some(if run.wake_count.unwrap_or_default() >= MAX_AGENT_WAKES {
                    format!("{name} 已用完 {MAX_AGENT_WAKES} 次唤醒机会，仍无法完成复核。")
                } else {
                    format!("{name} 运行失败，无法由队友唤醒。请查看成员详情。")
                });
            }
        }
        if !self.missing.is_empty() {
            return None;
        }
        if plan.unanimous {
            return (now.duration_since(*self.unanimous_since.get_or_insert(now)) >= RECOVERY)
                .then(|| {
                    if plan.advisory {
                        "全员已认可推荐方案，仍有成员未能及时退出。已保留认可结果。"
                    } else {
                        "全员已认可，仍有成员未能及时退出。已保留认可结果，等待你确认制作。"
                    }
                    .into()
                });
        }
        self.unanimous_since = None;
        if now.duration_since(self.progress) >= STALLED {
            let blocked = members
                .iter()
                .filter(|m| !m.agreed)
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
                .join("、");
            return Some(if plan.text.is_none() {
                let kind = if plan.advisory {
                    "推荐方案"
                } else {
                    "执行方案"
                };
                format!("连续 5 分钟没有新进展，团队还没定下{kind}。请补充关键取舍后继续。")
            } else if members.iter().any(|m| m.objection.is_some()) {
                format!("连续 5 分钟未能解决分歧。{blocked}尚未认可，请查看具体意见。")
            } else {
                format!("连续 5 分钟没有新进展。{blocked}尚未确认当前方案。")
            });
        }
        None
    }
}

impl Store {
    /// 检查和暂停共用一个事务，避免新意见、成功唤醒或手动停止被迟到的检查覆盖。
    pub fn pause_stalled_review(
        &mut self,
        root: &str,
        guard: &mut ReviewGuard,
        now: Instant,
    ) -> Result<bool, AppError> {
        let tx = self.connection.transaction()?;
        let state = Self::dispatch_snapshot_from(&tx, self.dispatch_cache.get_mut().as_ref())?;
        let Some(plan) = super::review_plan(&tx, root, &state)? else {
            return Ok(false);
        };
        let mut runs = tx
            .prepare_cached(
                "SELECT payload FROM chat_runs WHERE id IN (
              SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1) ORDER BY rowid",
            )?
            .query_map([root], run_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        if !runs.iter().any(|r| r.status == ChatStatus::Running)
            || runs.iter().any(|r| r.status == ChatStatus::Cancelling)
        {
            return Ok(false);
        }
        let feedback: Option<u32> = tx.query_row(
            "SELECT max(sequence) FROM agent_messages
            WHERE root_run=?1 AND recipient IN ('@team','@host') AND sender='@user'",
            [root],
            |r| r.get(0),
        )?;
        let contributors = if plan.text.is_none() {
            tx.query_row(
                "SELECT count(DISTINCT sender) FROM agent_messages WHERE root_run=?1
                 AND recipient='@team' AND sender<>'@user' AND sequence>?2 AND body->>'$.plan' IS NULL",
                rusqlite::params![root, feedback.unwrap_or_default()],
                |r| r.get::<_, u32>(0).map(|n| n as usize),
            )?
        } else {
            0
        };
        let Some(reason) = guard.reason(now, &plan, &runs, feedback, contributors) else {
            return Ok(false);
        };
        for run in runs.iter_mut().filter(|r| r.status == ChatStatus::Running) {
            run.status = ChatStatus::Cancelling;
            run.message = format!("正在暂停讨论。{reason}");
            run.review_pause = Some(reason.clone());
            save_run(&tx, run)?;
        }
        tx.commit()?;
        Ok(true)
    }
}
