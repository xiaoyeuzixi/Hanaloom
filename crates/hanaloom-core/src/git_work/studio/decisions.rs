//! 条件只读取项目内明确指定的文件或本机时钟；复议必须由用户显式发出。
use super::{
    AppError, Session, Snapshot, Store, StudioAction, StudioReceipt, StudioResult, conflict, files,
    invalid, project, session, uid,
};
use crate::{
    ChatStart,
    git_work::workspace::{checked, linked},
    storage::{commit_snapshot, storage_error},
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DecisionRule {
    Changed {
        path: String,
    },
    Present {
        path: String,
    },
    Contains {
        path: String,
        text: String,
    },
    Below {
        path: String,
        pointer: String,
        threshold: f64,
    },
    Above {
        path: String,
        pointer: String,
        threshold: f64,
    },
    Date {
        at: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionDraft {
    pub choice: String,
    pub reason: String,
    pub alternative: String,
    pub rule: DecisionRule,
}

#[derive(Debug, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DecisionState {
    Watching,
    Triggered,
    Acknowledged,
    Unavailable,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub id: String,
    pub draft: DecisionDraft,
    pub updated: String,
    pub original_run: Option<String>,
    pub state: DecisionState,
    pub observation: Option<String>,
    pub current_value: Option<f64>,
    pub issue: Option<String>,
}

struct Observation {
    key: String,
    met: bool,
    number: Option<f64>,
}

fn issue() -> AppError {
    AppError::new(
        "decision_condition",
        "无法核对条件。请检查项目文件、日期、JSON 路径和数值。",
    )
}

fn file_value(root: &str, path: &str, only_exists: bool) -> Result<Option<Vec<u8>>, AppError> {
    if !files::allowed(path) || path.len() > 2048 {
        return Err(issue());
    }
    let root = Path::new(root).canonicalize().map_err(|_| issue())?;
    let mut candidate = root.clone();
    for part in path.split('/') {
        candidate.push(part);
        match fs::symlink_metadata(&candidate) {
            Ok(meta) if linked(&meta) => return Err(issue()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(issue()),
            Ok(_) => (),
        }
    }
    let target = checked(&root, path)?;
    if !target.is_file() {
        return Err(issue());
    }
    if only_exists {
        return Ok(Some(Vec::new()));
    }
    let mut bytes = vec![];
    fs::File::open(target)
        .map_err(|_| issue())?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| issue())?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(AppError::new(
            "decision_file",
            "条件文件大于 4 MiB，请改用较小的指标文件。",
        ));
    }
    Ok(Some(bytes))
}

impl DecisionRule {
    fn check(
        &self,
        state: &Snapshot,
        owner: &Session,
        baseline: &str,
    ) -> Result<Observation, AppError> {
        let read =
            |p: &str, exists| file_value(&project(state, &owner.project_id)?.path, p, exists);
        let yes = |met: bool| Observation {
            key: met.to_string(),
            met,
            number: None,
        };
        Ok(match self {
            Self::Date { at } => {
                let ms = chrono::DateTime::parse_from_rfc3339(at)
                    .map_err(|_| issue())?
                    .timestamp_millis();
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| issue())?
                    .as_millis() as i64;
                yes(now >= ms)
            }
            Self::Present { path } => yes(read(path, true)?.is_some()),
            Self::Changed { path } => {
                let key = read(path, false)?
                    .as_deref()
                    .map_or_else(|| "absent".into(), files::digest);
                Observation {
                    met: key != baseline,
                    key,
                    number: None,
                }
            }
            Self::Contains { path, text } => {
                if text.trim().is_empty() || text.len() > 4096 {
                    return Err(issue());
                }
                let bytes = read(path, false)?.ok_or_else(issue)?;
                yes(std::str::from_utf8(&bytes)
                    .map_err(|_| issue())?
                    .contains(text))
            }
            Self::Above {
                path,
                pointer,
                threshold,
            }
            | Self::Below {
                path,
                pointer,
                threshold,
            } => {
                if !threshold.is_finite() || pointer.len() > 1024 {
                    return Err(issue());
                }
                let data: serde_json::Value =
                    serde_json::from_slice(&read(path, false)?.ok_or_else(issue)?)
                        .map_err(|_| issue())?;
                let n = data
                    .pointer(pointer)
                    .and_then(|v| v.as_f64())
                    .filter(|n| n.is_finite())
                    .ok_or_else(issue)?;
                let met = if matches!(self, Self::Above { .. }) {
                    n > *threshold
                } else {
                    n < *threshold
                };
                Observation {
                    key: n.to_string(),
                    met,
                    number: Some(n),
                }
            }
        })
    }
}

impl Store {
    pub(super) fn studio_memory(
        &self,
        owner: &Session,
        state: &Snapshot,
        overview: bool,
    ) -> Result<StudioResult, AppError> {
        let decisions = self.studio_decisions(owner, state)?;
        let mut watching = !decisions.is_empty();
        let mut reminders = std::collections::BTreeMap::new();
        if overview {
            let mut statement = self
                .connection
                .prepare("SELECT DISTINCT owner,project FROM studio_decisions WHERE owner<>?1")?;
            let mut rows = statement.query([&owner.id])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let Ok(other) = session(state, &id) else {
                    continue;
                };
                if other.project_id != row.get::<_, String>(1)? {
                    continue;
                }
                watching = true;
                let count = self
                    .studio_decisions(other, state)?
                    .iter()
                    .filter(|v| v.state == DecisionState::Triggered)
                    .count();
                if count > 0 {
                    reminders.insert(id, count as u32);
                }
            }
        }
        Ok(StudioResult::Decisions {
            decisions,
            watching,
            reminders,
        })
    }

    fn studio_decisions(
        &self,
        owner: &Session,
        state: &Snapshot,
    ) -> Result<Vec<Decision>, AppError> {
        let mut statement = self.connection.prepare(
            "SELECT id,draft,baseline,acknowledged,original_run,updated FROM studio_decisions
            WHERE owner=?1 AND project=?2 ORDER BY updated DESC,rowid DESC",
        )?;
        let mut rows = statement.query(params![owner.id, owner.project_id])?;
        let mut decisions = vec![];
        while let Some(row) = rows.next()? {
            let draft: DecisionDraft =
                serde_json::from_str(&row.get::<_, String>(1)?).map_err(storage_error)?;
            let baseline: String = row.get(2)?;
            let acknowledged: Option<String> = row.get(3)?;
            let observation = draft.rule.check(state, owner, &baseline);
            let status = match &observation {
                Err(_) => DecisionState::Unavailable,
                Ok(v) if !v.met => DecisionState::Watching,
                Ok(v) if acknowledged.as_ref() == Some(&v.key) => DecisionState::Acknowledged,
                Ok(_) => DecisionState::Triggered,
            };
            decisions.push(Decision {
                id: row.get(0)?,
                updated: row.get(5)?,
                original_run: row.get(4)?,
                draft,
                state: status,
                current_value: observation.as_ref().ok().and_then(|o| o.number),
                observation: observation.as_ref().ok().map(|o| o.key.clone()),
                issue: observation.err().map(|e| e.message),
            });
        }
        Ok(decisions)
    }

    pub fn studio_decide(
        &mut self,
        owner_id: &str,
        revision: u32,
        action: StudioAction,
    ) -> Result<StudioReceipt, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::snapshot_from(&tx)?;
        if state.revision != revision {
            return Err(conflict());
        }
        let owner = session(&state, owner_id)?;
        let changed = match action {
            StudioAction::Remember { id, draft, run_id } => {
                if draft.choice.trim().is_empty()
                    || draft.reason.trim().is_empty()
                    || draft.choice.chars().count() > 500
                    || draft.reason.chars().count() > 6000
                    || draft.alternative.chars().count() > 6000
                {
                    return Err(AppError::new(
                        "decision_input",
                        "请填写决策和依据，并核对长度。",
                    ));
                }
                let observation = draft.rule.check(&state, owner, "")?;
                let data = serde_json::to_string(&draft).map_err(storage_error)?;
                if let Some(id) = id {
                    if run_id.is_some() {
                        return Err(invalid());
                    }
                    tx.execute("UPDATE studio_decisions SET draft=?1,baseline=?2,acknowledged=NULL,updated=strftime('%Y-%m-%dT%H:%M:%fZ','now')
                        WHERE id=?3 AND owner=?4 AND project=?5",params![data,observation.key,id,owner.id,owner.project_id])?
                } else {
                    let run=tx.query_row("SELECT id FROM chat_runs WHERE session_id=?1 AND payload->>'$.projectId'=?2
                        AND (?3 IS NULL OR id=?3) ORDER BY rowid DESC LIMIT 1",
                        params![owner_id,owner.project_id,run_id],|r|r.get::<_,String>(0)).optional()?;
                    if run_id.is_some() && run.is_none() {
                        return Err(invalid());
                    }
                    tx.execute("INSERT INTO studio_decisions(id,owner,project,draft,baseline,original_run) VALUES(?1,?2,?3,?4,?5,?6)",
                        params![uid(),owner.id,owner.project_id,data,observation.key,run])?
                }
            }
            StudioAction::Acknowledge { id, observation } => {
                let (draft,baseline):(String,String)=tx.query_row("SELECT draft,baseline FROM studio_decisions WHERE id=?1 AND owner=?2 AND project=?3",
                    params![id,owner.id,owner.project_id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(invalid)?;
                let draft: DecisionDraft = serde_json::from_str(&draft).map_err(storage_error)?;
                let now = draft.rule.check(&state, owner, &baseline)?;
                if now.key != observation || !now.met {
                    return Err(conflict());
                }
                tx.execute(
                    "UPDATE studio_decisions SET acknowledged=?1 WHERE id=?2",
                    params![observation, id],
                )?
            }
            StudioAction::Forget { id } => tx.execute(
                "DELETE FROM studio_decisions WHERE id=?1 AND owner=?2 AND project=?3",
                params![id, owner.id, owner.project_id],
            )?,
            _ => return Err(invalid()),
        };
        if changed != 1 {
            return Err(invalid());
        }
        commit_snapshot(&tx, &mut state, "studio.decision")?;
        tx.commit()?;
        Ok(StudioReceipt {
            revision: state.revision,
            sessions: vec![],
            failures: vec![],
        })
    }

    pub fn studio_revisit(
        &self,
        owner_id: &str,
        revision: u32,
        id: &str,
        text: String,
        request_id: String,
    ) -> Result<ChatStart, AppError> {
        let state = self.dispatch_snapshot()?;
        let owner = session(&state, owner_id)?;
        if Uuid::parse_str(&request_id).is_err()
            || text.trim().is_empty()
            || text.chars().count() > 20_000
        {
            return Err(invalid());
        }
        let owned: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM studio_decisions WHERE id=?1 AND owner=?2 AND project=?3)",
            params![id, owner_id, owner.project_id],
            |r| r.get(0),
        )?;
        if !owned {
            return Err(invalid());
        }
        Ok(ChatStart {
            expected_revision: revision,
            session: owner.clone(),
            text,
            request_id,
            image_ids: vec![],
            retry_of: None,
        })
    }
}
