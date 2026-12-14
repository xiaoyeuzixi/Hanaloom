use crate::storage::storage_error;
use crate::{AppError, ChatEntry, ChatRole, ChatRun, Store, UsageTotals};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TraceKind {
    Started,
    Progress,
    Tool,
    Activity,
    Summary,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum StepPhase {
    Started,
    Completed,
    Failed,
    Note,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolActivity {
    pub call: String,
    pub phase: StepPhase,
    pub label: String,
    pub input: String,
    pub output: String,
}

#[derive(Debug, Serialize, TS)]
pub struct ActivityRow {
    pub sequence: u32,
    pub at: String,
    pub step: ToolActivity,
}

#[derive(Debug, Serialize, TS)]
pub struct RunTrace {
    pub sequence: u32,
    pub at: String,
    pub kind: TraceKind,
    pub detail: String,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MemberInspection {
    pub member_usage: UsageTotals,
    pub run_usage: UsageTotals,
    pub run: Option<ChatRun>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub role: Option<String>,
    pub older: Option<String>,
    pub newer: Option<String>,
    pub trace: Vec<RunTrace>,
    pub entries: Vec<ChatEntry>,
}

pub(crate) fn trace(
    db: &Connection,
    id: &str,
    kind: TraceKind,
    detail: &str,
) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO run_trace(run_id,kind,detail) VALUES(?1,?2,?3)",
        params![
            id,
            serde_json::to_string(&kind).map_err(storage_error)?,
            detail
        ],
    )?;
    Ok(())
}

// 普通会话直接按会话标识读取，协作者由根会话定位其独立记录。
const SCOPED: &str = "SELECT r.rowid AS pos,r.id,r.payload FROM chat_runs r WHERE
    (r.session_id=?1 OR r.session_id IN (SELECT session_id FROM agent_links WHERE root_session=?1))
    AND json_extract(r.payload,'$.member.id')=?2";

impl Store {
    /// 聊天按游标读取当前运行的公开活动。旧版只存摘要，按原记录展示。
    pub fn run_activity(&self, id: &str, after: u32) -> Result<Vec<ActivityRow>, AppError> {
        let mut stmt = self.connection.prepare_cached(
            r#"SELECT sequence,at,kind,detail FROM run_trace
            WHERE run_id=?1 AND sequence>?2 AND kind IN ('"activity"','"summary"','"tool"')
            ORDER BY sequence LIMIT 64"#,
        )?;
        let mut rows = stmt.query(params![id, after])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            let kind: String = row.get(2)?;
            let detail: String = row.get(3)?;
            let step = if kind == "\"activity\"" {
                serde_json::from_str(&detail).map_err(storage_error)?
            } else {
                let summary = kind == "\"summary\"";
                ToolActivity {
                    call: String::new(),
                    phase: StepPhase::Note,
                    label: if summary {
                        "公开摘要".into()
                    } else {
                        detail.clone()
                    },
                    input: String::new(),
                    output: if summary { detail } else { String::new() },
                }
            };
            items.push(ActivityRow {
                sequence: row.get(0)?,
                at: row.get(1)?,
                step,
            });
        }
        Ok(items)
    }

    pub fn validate_preview_name(path: &str) -> Result<(), AppError> {
        let valid = path
            .strip_prefix("review/")
            .unwrap_or(path)
            .strip_prefix("preview-")
            .and_then(|s| s.strip_suffix(".png"))
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
        if !valid {
            return Err(AppError::new(
                "browser_control",
                "页面截图回执缺少有效文件名。",
            ));
        }
        Ok(())
    }

    /// 浏览器截图是工作区产物，原图保留在项目中，历史记录只存相对路径。
    pub fn record_project_preview(&self, id: &str, path: &str) -> Result<(), AppError> {
        Self::validate_preview_name(path)?;
        self.connection.execute(
            "INSERT OR IGNORE INTO project_images(run_id,path) SELECT id,?2 FROM chat_runs
             WHERE id=?1 AND status='running'",
            params![id, path],
        )?;
        self.record_tool_step(id, &format!("已渲染项目并保存截图 · {path}"))
    }

    pub fn record_tool_step(&self, id: &str, label: &str) -> Result<(), AppError> {
        if self
            .chat_run(id)?
            .is_some_and(|r| r.status == crate::ChatStatus::Running)
        {
            trace(&self.connection, id, TraceKind::Tool, label)?;
        }
        Ok(())
    }
    pub fn record_public_summary(&mut self, id: &str, detail: &str) -> Result<(), AppError> {
        let detail = detail.trim();
        if !detail.is_empty()
            && self
                .chat_run(id)?
                .is_some_and(|r| r.status == crate::ChatStatus::Running)
        {
            trace(&self.connection, id, TraceKind::Summary, detail)?;
        }
        Ok(())
    }

    pub fn member_inspection(
        &self,
        session: &str,
        member: &str,
        selected: Option<&str>,
    ) -> Result<MemberInspection, AppError> {
        let db = &self.connection;
        let row:Option<(String,Option<String>,Option<String>)>=db.query_row(&format!(
            "WITH scoped AS ({SCOPED}), attempts AS (SELECT *,lag(id) OVER(ORDER BY pos) older,lead(id) OVER(ORDER BY pos) newer FROM scoped)
             SELECT payload,older,newer FROM attempts WHERE ?3 IS NULL OR id=?3 ORDER BY pos DESC LIMIT 1"),
             params![session,member,selected],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if selected.is_some() && row.is_none() {
            return Err(AppError::new("run_missing", "此回合不属于当前会话成员。"));
        }
        let (run, older, newer) = match row {
            Some((body, older, newer)) => (
                Some(serde_json::from_str::<ChatRun>(&body).map_err(storage_error)?),
                older,
                newer,
            ),
            None => (None, None, None),
        };
        let usage = |id: Option<&str>| -> Result<UsageTotals, AppError> {
            db.query_row(&format!("WITH scoped AS ({SCOPED}), per_run AS (
                SELECT s.id,count(u.run_id)>0 reported,sum(u.input) i,sum(u.output) o,sum(u.total) t,sum(u.cached) c,
                sum(CASE WHEN u.cached IS NOT NULL THEN u.input END) eligible
                FROM scoped s LEFT JOIN model_usage u ON u.run_id=s.id WHERE ?3 IS NULL OR s.id=?3 GROUP BY s.id)
                SELECT count(*),coalesce(sum(reported),0),count(c),sum(i),sum(o),sum(t),sum(c),sum(eligible) FROM per_run"),
                params![session,member,id],|r|Ok(UsageTotals{runs:r.get(0)?,reported_runs:r.get(1)?,cache_runs:r.get(2)?,input:r.get(3)?,output:r.get(4)?,total:r.get(5)?,cached:r.get(6)?,cache_input:r.get(7)?})).map_err(storage_error)
        };
        let member_usage = usage(None)?;
        let mut trace = Vec::new();
        let mut entries = Vec::new();
        let mut run_usage = UsageTotals::default();
        if let Some(attempt) = &run {
            run_usage = usage(Some(&attempt.id))?;
            // 外部检查接口沿用简短回执。命令和输出仅通过本机聊天面板读取。
            let mut stmt = db.prepare(
                r#"SELECT sequence,
                CASE WHEN kind='"activity"' THEN '"tool"' ELSE kind END,
                CASE WHEN kind='"activity"' THEN json_extract(detail,'$.label') ELSE detail END,at
                FROM run_trace WHERE run_id=?1 ORDER BY sequence"#,
            )?;
            let mut rows = stmt.query([&attempt.id])?;
            while let Some(r) = rows.next()? {
                trace.push(RunTrace {
                    sequence: r.get(0)?,
                    kind: serde_json::from_str(&r.get::<_, String>(1)?).map_err(storage_error)?,
                    detail: r.get(2)?,
                    at: r.get(3)?,
                });
            }
            let mut stmt = db.prepare(
                "SELECT e.sequence,e.role,e.text,o.sequence IS NOT NULL
                FROM chat_entries e LEFT JOIN mcp_message_origins o USING(sequence)
                WHERE e.run_id=?1 AND e.role IN ('user','assistant') ORDER BY e.sequence",
            )?;
            let rows = stmt.query_map([&attempt.id], |r| {
                Ok(ChatEntry {
                    images: if r.get_ref(1)?.as_str()? == "user" {
                        attempt.images.clone()
                    } else {
                        vec![]
                    },
                    external: r.get(3)?,
                    paragraph_refs: None,
                    citations: None,
                    sequence: r.get(0)?,
                    run_id: attempt.id.clone(),
                    role: if r.get_ref(1)?.as_str()? == "user" {
                        ChatRole::User
                    } else {
                        ChatRole::Assistant
                    },
                    text: r.get(2)?,
                })
            })?;
            entries = rows.collect::<Result<_, _>>()?;
            self.resolve_citations(&mut entries)?;
        }
        Ok(MemberInspection {
            member_usage,
            run_usage,
            role: run
                .as_ref()
                .map(|r| self.team_role(r))
                .transpose()?
                .flatten(),
            run,
            older,
            newer,
            trace,
            entries,
        })
    }
}
