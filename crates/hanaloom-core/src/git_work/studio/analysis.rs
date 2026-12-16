//! 只从本次讨论的公开正文提取线索。票数和异议状态始终取自同版方案的正式表态。
use super::{AppError, Session, Snapshot, Store, StudioResult, invalid};
use crate::{ChatStatus, TaskMode, WebSource};
use regex::Regex;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::{collections::HashSet, sync::LazyLock};
use ts_rs::TS;

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisMember {
    pub run_id: String,
    pub name: String,
    pub model: Option<String>,
    pub agreed: bool,
    pub objected: bool,
    pub status: ChatStatus,
}

#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    Proposal,
    Agreement,
    Objection,
    Post,
    Reply,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisSource {
    pub kind: SourceKind,
    pub sequence: u32,
    pub run_id: String,
    pub proposal: Option<u32>,
    pub text: String,
    pub citations: Vec<WebSource>,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum FindingKind {
    Objection,
    EarlierObjection,
    Concern,
    Evidence,
    Condition,
    Capacity,
    Forecast,
    Question,
    Suggestion,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub kind: FindingKind,
    /// 指向同一份报告的原文下标。消息序号和最终答复序号属于不同的序列。
    pub source: u32,
    pub quote: String,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct StudioAnalysis {
    pub run_id: String,
    pub proposal: Option<u32>,
    pub unanimous: bool,
    pub missing: u32,
    pub members: Vec<AnalysisMember>,
    pub sources: Vec<AnalysisSource>,
    pub findings: Vec<Finding>,
    pub omitted: bool,
}

// 这些规则只给原句分组。推测性的容量和预测前提在界面上以待核查的问题呈现。
fn signals(sentence: &str) -> impl Iterator<Item = FindingKind> + '_ {
    use FindingKind::*;
    static RULES: LazyLock<Vec<(FindingKind, Regex)>> = LazyLock::new(|| {
        [
            (Question, r"是否|待[你您]?(决定|确认|选择|拍板)|需[你您](决定|确认)|(?:由|交).{0,14}(决定|确认|选择|拍板)|[?？]$|\b(?:open question|you decide|needs? (?:your )?(?:decision|approval)|to be confirmed|up to you)\b"),
            (Condition, r"前提|假定|假设|依赖|取决于|只有|除非|若|如果|仅在|条件是|需要满足|\b(?:if|unless|provided that|depends? on|assuming|assumption|requires?)\b"),
            (Concern, r"不赞成|不建议|不同意|反对|不支持|不可行|无法满足|有异议|不成立|有争议|质疑|\b(?:disagree|object to|cannot support|not feasible|oppose|against this)\b"),
            (Evidence, r"依据[：:]|根据|实测|数据表明|来源[：:]|https?://|\d[\d,.]*\s*(?:%|％|[元人次倍天秒席份张个户万亿台笔周月年小时]|(?:ms|s|kb|mb|gb|users?|seats?|days?|hours?)\b|[×÷+*/=<>≤≥])|\b(?:source|based on|measured|evidence|benchmark)\b"),
            (Capacity, r"满座|满负荷|全员到场|全部售出|零故障|全部成功|100\s*[%％]|\b(?:sell out|sold out|full capacity|zero downtime)\b"),
            (Forecast, r"预计|预测|推算|按此趋势|线性增长|年化|外推|\b(?:forecast|extrapolat\w*|projected|annualized|at this rate)\b"),
            (Suggestion, r"建议|主张|推荐|优先考虑|倾向|替代方案|\b(?:recommend|suggest|propose|prefer|alternative)\b"),
        ].into_iter().map(|(kind, pattern)| (kind, Regex::new(&format!("(?i){pattern}")).expect("静态规则"))).collect()
    });
    RULES
        .iter()
        .filter_map(move |(kind, re)| re.is_match(sentence).then_some(*kind))
}

impl StudioAnalysis {
    fn extract(&mut self) {
        use FindingKind::*;
        let mut seen = HashSet::new();
        let mut voted = HashSet::new();
        for (index, source) in self.sources.iter().enumerate().rev() {
            let mut push = |kind, quote: &str| {
                if self.findings.len() >= 500 {
                    self.omitted = true;
                } else {
                    self.findings.push(Finding {
                        kind,
                        source: index as u32,
                        quote: quote.chars().take(450).collect(),
                    });
                }
            };
            if matches!(source.kind, SourceKind::Agreement | SourceKind::Objection) {
                let active = source.proposal.is_some()
                    && source.proposal == self.proposal
                    && voted.insert(&source.run_id);
                if source.kind == SourceKind::Agreement {
                    continue;
                }
                let current = active
                    && self
                        .members
                        .iter()
                        .any(|m| m.run_id == source.run_id && m.objected);
                push(
                    if current { Objection } else { EarlierObjection },
                    &source.text,
                );
                if !current {
                    continue;
                }
            }
            // 旧提案仍可回看，不能把其条件和待决问题混入当前建议。
            if source.proposal != self.proposal {
                continue;
            }
            let mut counts = std::collections::HashMap::<FindingKind, u8>::new();
            for sentence in source
                .text
                .split_inclusive(['。', '！', '？', '?', '!', '；', ';', '\n'])
                .flat_map(|line| line.split(". "))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                for kind in signals(sentence) {
                    let count = counts.entry(kind).or_default();
                    if *count < 3 && seen.insert((kind, &source.run_id, sentence)) {
                        push(kind, sentence);
                        *count += 1;
                    }
                }
            }
        }
    }
}

impl Store {
    pub(super) fn studio_analysis(
        &self,
        owner: &Session,
        state: &Snapshot,
        requested: Option<String>,
    ) -> Result<StudioResult, AppError> {
        let task = state
            .task(&owner.id)
            .filter(|t| t.mode != TaskMode::Single)
            .ok_or_else(invalid)?;
        let root = self
            .connection
            .query_row(
                "SELECT id FROM chat_runs WHERE session_id=?1 AND payload->>'$.projectId'=?2
             AND (?3 IS NULL OR id=?3) AND (id=?1 OR payload->>'$.teamContinuation'=1
             OR EXISTS(SELECT 1 FROM agent_links WHERE root_run=chat_runs.id))
             ORDER BY rowid DESC LIMIT 1",
                params![owner.id, owner.project_id, requested],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        let Some(root) = root else {
            return if requested.is_some() {
                Err(invalid())
            } else {
                Ok(StudioResult::Analysis { report: None })
            };
        };
        let results = self.task_results(&owner.id, &root)?;
        let plan = results.plan.as_ref();
        let proposal = plan.filter(|p| p.text.is_some()).and_then(|p| p.id);
        let mut members = vec![];
        let mut joined = HashSet::new();
        let mut stmt = self.connection.prepare(
            "SELECT payload FROM chat_runs WHERE id IN (SELECT ?1 UNION ALL SELECT run_id FROM agent_links WHERE root_run=?1) ORDER BY rowid"
        )?;
        for entry in stmt.query_map([&root], crate::chat::run_from_row)? {
            let run = entry?;
            joined.insert(run.member.id);
            let vote = plan.and_then(|p| p.members.iter().find(|m| m.run_id == run.id));
            members.push(AnalysisMember {
                run_id: run.id,
                name: run.member.name,
                model: run.resolved_model.map(|m| m.model_id),
                agreed: vote.is_some_and(|m| m.agreed),
                objected: vote.is_some_and(|m| m.objection.is_some()),
                status: run.status,
            });
        }
        let missing = task
            .start_members
            .iter()
            .filter(|id| !joined.contains(*id))
            .count() as u32;
        let mut report = StudioAnalysis {
            run_id: root.clone(),
            proposal,
            unanimous: plan.is_some_and(|p| p.unanimous),
            members,
            missing,
            sources: vec![],
            findings: vec![],
            omitted: false,
        };
        let mut after = 0;
        let mut context = None;
        let mut size = 0;
        if task.mode != TaskMode::Brainstorm {
            loop {
                let posts = self.team_posts(&root, after)?;
                if posts.is_empty() {
                    break;
                }
                for post in posts {
                    after = post.sequence;
                    if post.run_id.is_empty() {
                        if post.plan.as_deref() == Some("feedback") {
                            context = None;
                        }
                        continue;
                    }
                    let (kind, version) = match post.plan.as_deref() {
                        Some("propose") => {
                            context = Some(post.sequence);
                            (SourceKind::Proposal, context)
                        }
                        Some("object") => (SourceKind::Objection, post.reply_to),
                        Some("agree") => (SourceKind::Agreement, post.reply_to),
                        _ => (SourceKind::Post, context),
                    };
                    size += post.text.len();
                    report.sources.push(AnalysisSource {
                        kind,
                        proposal: version,
                        sequence: post.sequence,
                        run_id: post.run_id,
                        text: post.text,
                        citations: vec![],
                    });
                }
            }
        }
        for reply in results.replies {
            size += reply.text.len();
            report.sources.push(AnalysisSource {
                kind: SourceKind::Reply,
                proposal,
                sequence: reply.sequence,
                run_id: reply.run_id,
                text: reply.text,
                citations: reply.citations.unwrap_or_default(),
            });
        }
        // 保留完整发言，优先同版表态和近期材料。超长讨论明确告知界面有省略。
        if size > 2 * 1024 * 1024 {
            report.sources.retain(|s| {
                if size <= 2 * 1024 * 1024
                    || (s.proposal == proposal
                        && matches!(
                            s.kind,
                            SourceKind::Objection | SourceKind::Proposal | SourceKind::Agreement
                        ))
                {
                    return true;
                }
                report.omitted = true;
                size -= s.text.len();
                false
            });
        }
        report.extract();
        Ok(StudioResult::Analysis {
            report: Some(report),
        })
    }
}
