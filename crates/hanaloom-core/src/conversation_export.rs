mod privacy;
pub(crate) use privacy::hide_private_location;

use crate::{AppError, Snapshot, Store, storage::storage_error};
use privacy::Privacy;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum DocumentSection {
    Summary,
    Sources,
    Deliveries,
}

#[derive(Serialize, TS)]
pub struct DocumentPart {
    pub kind: DocumentSection,
    pub label: String,
    pub markdown: String,
}

#[derive(Serialize, TS)]
pub struct ConversationDocument {
    pub heading: String,
    pub parts: Vec<DocumentPart>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentCursor {
    offset: usize,
    digest: String,
}

pub(crate) fn document_page(
    text: &str,
    cursor: Option<&DocumentCursor>,
) -> Result<serde_json::Value, AppError> {
    use sha2::{Digest, Sha256};
    const PAGE: usize = 96 * 1024;
    let start = cursor.map_or(0, |c| c.offset);
    let digest = if cursor.is_some() || text.len() > PAGE {
        Sha256::digest(text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    } else {
        String::new()
    };
    if cursor
        .is_some_and(|c| c.digest != digest || start >= text.len() || !text.is_char_boundary(start))
    {
        return Err(AppError::new(
            "export_cursor",
            "文档或所选范围已改变，请从第一页重新读取。",
        ));
    }
    let end = text.floor_char_boundary((start + PAGE).min(text.len()));
    let next = (end < text.len()).then_some(DocumentCursor {
        offset: end,
        digest,
    });
    Ok(serde_json::json!({"markdown":&text[start..end], "nextCursor":next}))
}

impl ConversationDocument {
    fn add(&mut self, kind: DocumentSection, label: &str, body: String) {
        if !body.trim().is_empty() {
            self.parts.push(DocumentPart {
                kind,
                label: label.into(),
                markdown: format!("## {label}\n\n{}", body.trim()),
            });
        }
    }

    pub fn markdown(&self, selection: Option<&[DocumentSection]>) -> Option<String> {
        let mut parts = self
            .parts
            .iter()
            .filter(|part| selection.is_none_or(|s| s.contains(&part.kind)))
            .peekable();
        parts.peek()?;
        let mut text = self.heading.clone();
        for part in parts {
            write!(text, "\n\n{}", part.markdown).unwrap();
        }
        text.push('\n');
        Some(text)
    }
}

#[cfg(test)]
mod tests;

// 续聊拥有独立的运行会话。外部读取还要限制到当前授权项目，不能沿旧项目记录越界。
const RUNS: &str = "WITH runs AS (
    SELECT r.rowid AS ordinal,r.* FROM chat_runs r
    WHERE (r.session_id=?1 OR r.id IN (SELECT run_id FROM agent_links WHERE root_session=?1))
    AND (?2 IS NULL OR r.payload->>'$.projectId'=?2)
)";

impl Store {
    pub fn conversation_document(&self, session: &str) -> Result<ConversationDocument, AppError> {
        let _read = self.connection.unchecked_transaction()?;
        self.document_in_read(session, None)
    }

    pub(crate) fn document_in_read(
        &self,
        session: &str,
        project: Option<&str>,
    ) -> Result<ConversationDocument, AppError> {
        let snapshot = self.snapshot()?;
        let db = &self.connection;
        if !snapshot.sessions.iter().any(|s| s.id == session) {
            return Err(AppError::new("session_missing", "会话已移除，请重新打开。"));
        }
        let privacy = export_privacy(db, &snapshot, session, project)?;
        let mut result = ConversationDocument {
            heading: "# 会话记录".into(),
            parts: Vec::new(),
        };
        let mut summaries = String::new();
        {
            let mut query = db.prepare_cached(&format!(
                "{RUNS}
                SELECT r.payload->>'$.member.name',group_concat(e.text,char(10) ORDER BY e.sequence)
                FROM runs r JOIN chat_entries e ON e.run_id=r.id AND e.role='assistant'
                WHERE r.status='completed' GROUP BY r.id ORDER BY min(e.sequence)"
            ))?;
            let mut rows = query.query(params![session, project])?;
            while let Some(row) = rows.next()? {
                let name: String = row.get(0)?;
                let text: String = row.get(1)?;
                writeln!(
                    summaries,
                    "### {}\n\n{}\n",
                    privacy.label(&name),
                    privacy.body(&text)
                )
                .unwrap();
            }
        }
        result.add(DocumentSection::Summary, "会话回复", summaries);
        result.add(
            DocumentSection::Sources,
            "网页来源",
            sources(db, session, project, &privacy)?,
        );
        result.add(
            DocumentSection::Deliveries,
            "文件变更",
            file_changes(db, session, project, &privacy)?,
        );
        Ok(result)
    }
}

fn export_privacy(
    db: &Connection,
    state: &Snapshot,
    session: &str,
    project: Option<&str>,
) -> Result<Privacy, AppError> {
    let mut query = db.prepare_cached(&format!("{RUNS}
        SELECT DISTINCT payload->>'$.member.prompt' FROM runs WHERE length(trim(payload->>'$.member.prompt'))>0"))?;
    let mut prompts = query
        .query_map(params![session, project], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(personal) = state.sessions.iter().find(|s| s.id == session) {
        prompts.extend(
            personal
                .members
                .iter()
                .map(|m| m.prompt.clone())
                .filter(|s| !s.trim().is_empty()),
        );
    }
    for task in state.tasks.iter().filter(|t| t.session_id == session) {
        prompts.extend(
            std::iter::once(&task.preset.shared)
                .chain([&task.prompts.shared.text])
                .chain(task.prompts.members.values().map(|l| &l.text))
                .chain(task.collaborators.iter().map(|m| &m.prompt))
                .filter(|text| !text.trim().is_empty())
                .cloned(),
        );
    }
    prompts.sort_by_key(|p| std::cmp::Reverse(p.len()));
    prompts.dedup();
    let service_hosts = state
        .providers
        .iter()
        .map(|p| &p.base_url)
        .chain(state.search.iter().map(|s| &s.endpoint))
        .filter_map(|s| {
            url::Url::parse(s)
                .ok()?
                .host_str()
                .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        })
        .collect();
    Ok(Privacy {
        prompts,
        service_hosts,
    })
}

fn sources(
    db: &Connection,
    session: &str,
    project: Option<&str>,
    privacy: &Privacy,
) -> Result<String, AppError> {
    let mut query = db.prepare_cached(&format!("{RUNS}, refs AS (
        SELECT w.source->>'$.id' AS ref,w.source->>'$.title' AS title,w.source->>'$.url' AS url,w.fetched_at
        FROM runs r JOIN web_run_references w ON w.run_id=r.id WHERE w.own OR w.cited
        UNION SELECT w.ref,w.source->>'$.title',w.final_url,w.fetched_at FROM runs r JOIN web_cited_paragraphs w ON w.run_id=r.id)
        SELECT DISTINCT ref,title,url,strftime('%Y-%m-%d %H:%M:%S UTC',fetched_at,'unixepoch') FROM refs ORDER BY 4,1,2,3"))?;
    let mut rows = query.query(params![session, project])?;
    let mut body = String::new();
    while let Some(row) = rows.next()? {
        let field = |i| row.get::<_, String>(i).map_err(storage_error);
        let title = privacy.label(&field(1)?);
        let link = match privacy.public_link(&field(2)?) {
            Some(url) => format!("[{title}](<{url}>)"),
            None => format!("{title}（地址已隐藏）"),
        };
        writeln!(
            body,
            "- {link} · {} · {}",
            privacy.label(&field(0)?),
            field(3)?
        )
        .unwrap();
    }
    Ok(body)
}

fn file_changes(
    db: &Connection,
    session: &str,
    project: Option<&str>,
    privacy: &Privacy,
) -> Result<String, AppError> {
    let mut query = db.prepare_cached(&format!("{RUNS}, items AS (
        SELECT run_id,path AS file,'图片' AS change FROM project_images
        UNION ALL SELECT run_id,path,CASE WHEN undone THEN '已撤销' WHEN after_text IS NULL THEN '删除'
            WHEN before_text IS NULL THEN '新增' ELSE '修改' END FROM chat_file_edits)
        SELECT r.id,r.payload->>'$.member.name',i.file,i.change
        FROM runs r JOIN items i ON i.run_id=r.id
        ORDER BY r.ordinal,i.file"))?;
    let mut rows = query.query(params![session, project])?;
    let mut body = String::new();
    let mut previous = String::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let name: String = row.get(1)?;
        let path: String = row.get(2)?;
        let change: String = row.get(3)?;
        if previous != id {
            writeln!(body, "\n### {}\n", privacy.label(&name)).unwrap();
            previous = id;
        }
        let file = privacy
            .file(&path, !matches!(change.as_str(), "已撤销" | "删除"))
            .unwrap_or_else(|| "〔路径已隐藏〕".into());
        writeln!(body, "- {change} · {file}").unwrap();
    }
    if !body.is_empty() {
        body.insert_str(0, "文件路径相对于项目根目录。\n");
    }
    Ok(body)
}
