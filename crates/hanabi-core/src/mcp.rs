//! 外部桌面控制只受本机设置授权，与每次运行创建的工具端点相互独立。
use crate::{AppError, ChatStart, IncomingImage, Snapshot, Store, storage::storage_error};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::path::Path;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ExternalMcpAccess {
    Off,
    ReadOnly,
    Collaborate,
}

pub(crate) fn install(db: &Connection) -> Result<(), AppError> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS mcp_application(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),access TEXT NOT NULL CHECK(access IN ('off','readOnly','collaborate')),
            access_epoch INTEGER NOT NULL DEFAULT 0);
        INSERT OR IGNORE INTO mcp_application(singleton,access) VALUES(1,'off');
        CREATE TABLE IF NOT EXISTS mcp_message_origins(sequence INTEGER PRIMARY KEY,grant_id TEXT NOT NULL);
        CREATE TRIGGER IF NOT EXISTS external_entry_deleted AFTER DELETE ON chat_entries BEGIN
        DELETE FROM mcp_message_origins WHERE sequence=OLD.sequence; END;"
    )?;
    Ok(())
}

fn denied() -> AppError {
    AppError::new(
        "mcp_access",
        "当前 MCP 权限不允许这项操作，请在 Hanaloom 设置中检查外部访问。",
    )
}

fn access(db: &Connection) -> Result<ExternalMcpAccess, AppError> {
    let key: String = db.query_row(
        "SELECT access FROM mcp_application WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    match key.as_str() {
        "off" => Ok(ExternalMcpAccess::Off),
        "readOnly" => Ok(ExternalMcpAccess::ReadOnly),
        "collaborate" => Ok(ExternalMcpAccess::Collaborate),
        _ => Err(denied()),
    }
}

fn epoch(db: &Connection, expected: Option<u64>) -> Result<u64, AppError> {
    if access(db)? != ExternalMcpAccess::Collaborate {
        return Err(denied());
    }
    let value = db.query_row(
        "SELECT access_epoch FROM mcp_application WHERE singleton=1",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    let value = u64::try_from(value).map_err(storage_error)?;
    if expected.is_some_and(|e| e != value) {
        return Err(denied());
    }
    Ok(value)
}
pub(crate) fn check_epoch(db: &Connection, expected: u64) -> Result<(), AppError> {
    epoch(db, Some(expected)).map(|_| ())
}

pub(crate) fn authorize_send(
    db: &Connection,
    state: &Snapshot,
    input: &ChatStart,
    expected: u64,
    images: &[IncomingImage],
) -> Result<(), AppError> {
    epoch(db, Some(expected))?;
    let session = state
        .sessions
        .iter()
        .find(|s| s.id == input.session.id)
        .ok_or_else(denied)?;
    if session != &input.session
        || if input.retry_of.is_some() {
            !images.is_empty()
        } else {
            IncomingImage::ids(images)? != input.image_ids
        }
    {
        return Err(denied());
    }
    Ok(())
}

impl Store {
    pub fn external_mcp_access(&self) -> Result<ExternalMcpAccess, AppError> {
        access(&self.connection)
    }

    pub fn check_external_mcp_start(database: &Path, show_window: bool) -> Result<(), AppError> {
        let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| denied())?;
        match access(&db)? {
            ExternalMcpAccess::Off => Err(denied()),
            ExternalMcpAccess::ReadOnly if show_window => Err(denied()),
            _ => Ok(()),
        }
    }

    pub fn require_external_access(&self) -> Result<(), AppError> {
        if self.external_mcp_access()? == ExternalMcpAccess::Off {
            return Err(denied());
        }
        Ok(())
    }

    pub fn require_external_collaboration(&self) -> Result<(), AppError> {
        self.external_collaboration_epoch(None).map(|_| ())
    }

    pub fn external_collaboration_epoch(&self, expected: Option<u64>) -> Result<u64, AppError> {
        epoch(&self.connection, expected)
    }

    pub fn set_external_mcp_access(&mut self, mode: ExternalMcpAccess) -> Result<(), AppError> {
        let key = match mode {
            ExternalMcpAccess::Off => "off",
            ExternalMcpAccess::ReadOnly => "readOnly",
            ExternalMcpAccess::Collaborate => "collaborate",
        };
        self.connection.execute("UPDATE mcp_application SET access=?1, access_epoch=access_epoch+(access<>?1) WHERE singleton=1",[key])?;
        Ok(())
    }

    /// 按运行索引读取本机正在执行的单聊和团队成员，不拉取会话正文、提示词或工具输入。
    pub fn external_running(&self) -> Result<Vec<serde_json::Value>, AppError> {
        self.require_external_access()?;
        let mut query = self.connection.prepare_cached(
            "SELECT coalesce(a.root_session,r.session_id),coalesce(a.root_run,r.id),
                    r.id,r.status,r.payload->>'$.member.name'
             FROM chat_runs r LEFT JOIN agent_links a ON a.run_id=r.id
             WHERE r.status IN ('running','cancelling') ORDER BY r.rowid",
        )?;
        query
            .query_map([], |row| {
                Ok(serde_json::json!({
                    "sessionId":row.get::<_, String>(0)?,
                    "rootRunId":row.get::<_, String>(1)?,
                    "runId":row.get::<_, String>(2)?,
                    "status":row.get::<_, String>(3)?,
                    "name":row.get::<_, String>(4)?,
                }))
            })?
            .collect::<Result<_, _>>()
            .map_err(storage_error)
    }

    pub fn external_history(
        &self,
        input: &crate::HistoryQuery,
        archived: bool,
        sessions: Option<&[String]>,
    ) -> Result<crate::HistoryResults, AppError> {
        self.require_external_access()?;
        self.find_history(input, archived, sessions, true)
    }

    pub fn external_document(
        &self,
        session: &str,
        sections: Option<&[crate::DocumentSection]>,
        cursor: Option<&crate::DocumentCursor>,
    ) -> Result<serde_json::Value, AppError> {
        self.require_external_access()?;
        let snapshot = self.snapshot()?;
        let session = snapshot
            .sessions
            .iter()
            .find(|s| s.id == session)
            .ok_or_else(denied)?;
        let document = self.document_in_read(&session.id, Some(&session.project_id))?;
        let markdown = document
            .markdown(sections)
            .ok_or_else(|| AppError::new("export_empty", "所选范围暂无可导出的记录。"))?;
        crate::conversation_export::document_page(&markdown, cursor)
    }
}
