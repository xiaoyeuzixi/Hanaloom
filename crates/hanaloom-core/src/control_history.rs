use crate::storage::storage_error;
use crate::{AppError, Store};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS control_history (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
    revision TEXT NOT NULL, request_id TEXT NOT NULL,
    recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    payload TEXT NOT NULL, UNIQUE(session_id,revision,request_id)
);
CREATE INDEX IF NOT EXISTS control_history_session ON control_history(session_id, sequence);
";

#[derive(Clone, Copy, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ControlSurface {
    Browser,
    Desktop,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ControlOutcome {
    Unconfirmed,
    Completed,
    Rejected,
}

#[derive(Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ControlReceipt {
    pub sequence: u32,
    pub recorded_at: String,
    pub surface: ControlSurface,
    pub action: String,
    pub operator: String,
    pub outcome: ControlOutcome,
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ControlHistoryPage {
    pub receipts: Vec<ControlReceipt>,
    pub next_before: Option<u32>,
}

impl Store {
    /// 在投递前留下一条待确认回执。记录只含宿主给出的动作名和来源。
    pub fn begin_external_control(
        &self,
        session: &str,
        revision: &str,
        request: &str,
        surface: ControlSurface,
        action: &'static str,
    ) -> Result<u32, AppError> {
        let payload = serde_json::json!({
            "surface": surface,
            "action": action,
            "operator": "外部 MCP",
            "outcome": ControlOutcome::Unconfirmed,
        });
        let added = self.connection
            .execute(
                "INSERT INTO control_history(session_id,revision,request_id,payload) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(session_id,revision,request_id) DO NOTHING",
                params![session, revision, request, payload.to_string()],
            )?;
        if added == 0 {
            return Err(AppError::new(
                "control_receipt_exists",
                "操作已登记，请查看操控记录并核对原目标。",
            ));
        }
        u32::try_from(self.connection.last_insert_rowid()).map_err(storage_error)
    }

    /// 只更新当初留下的回执，删除会话后迟到的结果不会重新建立记录。
    pub fn finish_external_control(
        &self,
        sequence: u32,
        outcome: ControlOutcome,
    ) -> Result<(), AppError> {
        if outcome != ControlOutcome::Unconfirmed {
            let outcome = serde_json::to_string(&outcome).map_err(storage_error)?;
            self.connection.execute(
                "UPDATE control_history SET payload=json_set(payload,'$.outcome',json(?2))
                     WHERE sequence=?1 AND payload->>'$.outcome'='unconfirmed'",
                params![sequence, outcome],
            )?;
        }
        Ok(())
    }

    pub fn control_history(
        &self,
        session: &str,
        before: Option<u32>,
    ) -> Result<ControlHistoryPage, AppError> {
        const PAGE_SIZE: usize = 40;
        let root = self.root_session(session)?;
        let mut statement = self.connection.prepare_cached(
            "SELECT json_set(payload,'$.sequence',sequence,'$.recordedAt',recorded_at)
             FROM control_history WHERE session_id=?1 AND sequence<?2 ORDER BY sequence DESC LIMIT ?3",
        )?;
        let rows = statement.query_map(
            params![
                root,
                before.map(i64::from).unwrap_or(i64::MAX),
                PAGE_SIZE as i64 + 1
            ],
            |row| row.get::<_, String>(0),
        )?;
        let mut receipts: Vec<ControlReceipt> = rows
            .map(|row| serde_json::from_str(&row?).map_err(storage_error))
            .collect::<Result<_, _>>()?;
        let next_before = if receipts.len() > PAGE_SIZE {
            receipts.truncate(PAGE_SIZE);
            receipts.last().map(|receipt| receipt.sequence)
        } else {
            None
        };
        Ok(ControlHistoryPage {
            receipts,
            next_before,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Mutation, Session, Snapshot};

    #[test]
    fn control_receipts_survive_restart_until_their_session_is_deleted() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("hanaloom.db");
        let session = "原会话";
        let old = Store::open(&database).unwrap();
        let state = Snapshot {
            sessions: vec![Session {
                id: session.into(),
                title: "原聊天".into(),
                project_id: String::new(),
                members: vec![],
                archived: false,
            }],
            ..Default::default()
        };
        old.connection
            .execute(
                "UPDATE app_state SET payload=?1 WHERE id=1",
                [serde_json::to_string(&state).unwrap()],
            )
            .unwrap();
        drop(old);

        let store = Store::open(&database).unwrap();
        assert_eq!(store.snapshot().unwrap().sessions, state.sessions);
        assert!(
            store
                .control_history(session, None)
                .unwrap()
                .receipts
                .is_empty()
        );
        let add = |id: u32| {
            store.begin_external_control(
                session,
                "lease",
                &id.to_string(),
                ControlSurface::Desktop,
                "填写窗口控件",
            )
        };
        let initial = add(1).unwrap();
        store
            .finish_external_control(initial, ControlOutcome::Completed)
            .unwrap();
        store
            .finish_external_control(initial, ControlOutcome::Rejected)
            .unwrap();
        assert_eq!(add(1).unwrap_err().code, "control_receipt_exists");
        for id in 2..=41 {
            add(id).unwrap();
        }
        drop(store);

        let mut store = Store::open(&database).unwrap();
        assert!(
            store
                .control_history("另一会话", None)
                .unwrap()
                .receipts
                .is_empty()
        );
        let newest = store.control_history(session, None).unwrap();
        assert_eq!(newest.receipts.len(), 40);
        assert_eq!(newest.receipts[0].outcome, ControlOutcome::Unconfirmed);
        let earliest = store.control_history(session, newest.next_before).unwrap();
        assert_eq!(earliest.receipts.len(), 1);
        assert_eq!(earliest.receipts[0].sequence, initial);
        assert_eq!(earliest.receipts[0].outcome, ControlOutcome::Completed);
        assert!(earliest.next_before.is_none());

        store
            .apply(Mutation {
                expected_revision: state.revision,
                command: Command::DeleteSession {
                    session_id: session.into(),
                    confirmed_sessions: vec![session.into()],
                },
            })
            .unwrap();
        store
            .finish_external_control(initial, ControlOutcome::Completed)
            .unwrap();
        assert!(
            store
                .control_history(session, None)
                .unwrap()
                .receipts
                .is_empty()
        );
    }
}
