//! 桌面动作绑定宿主选定的窗口及本次观察。
use crate::{AppError, Store};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DesktopWindow {
    pub id: String,
    pub title: String,
    pub application: String,
}

#[derive(Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum DesktopCommand {
    State,
    Select { id: String },
    GiveControl,
    TakeControl,
    Focus,
    Stop,
}

#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DesktopTarget {
    pub window: DesktopWindow,
    pub revision: String,
    pub agent_enabled: bool,
    pub member: Option<String>,
    pub busy: bool,
    pub connected: bool,
    pub last_action: Option<String>,
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DesktopState {
    pub session_id: String,
    pub target: Option<DesktopTarget>,
    pub prepared: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum DesktopAction {
    Observe,
    Capture,
    ClickAt {
        observation: String,
        x: u16,
        y: u16,
    },
    Invoke {
        observation: String,
        element: u16,
    },
    SetText {
        observation: String,
        element: u16,
        value: String,
    },
    Scroll {
        observation: String,
        element: u16,
        down: bool,
    },
}

impl DesktopAction {
    pub fn observes(&self) -> bool {
        matches!(self, Self::Observe | Self::Capture)
    }

    pub fn requires_full_permission(&self) -> bool {
        matches!(
            self,
            Self::Invoke { .. } | Self::SetText { .. } | Self::ClickAt { .. }
        )
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Observe => "读取窗口控件",
            Self::Capture => "读取窗口画面",
            Self::ClickAt { .. } => "按画面点击窗口",
            Self::Invoke { .. } => "操作窗口控件",
            Self::SetText { .. } => "填写窗口控件",
            Self::Scroll { .. } => "滚动窗口控件",
        }
    }
}

impl Store {
    /// 草稿和已保存聊天沿用同一个标识。协作者共用发起会话的窗口。
    pub fn active_desktop_session(&self, session: &str) -> Result<String, AppError> {
        let state = self.snapshot()?;
        let shown = state
            .active_session_id
            .as_deref()
            .or_else(|| state.chat_draft.as_ref().map(|draft| draft.id.as_str()));
        let Some(shown) = shown.filter(|_| state.view == crate::View::Chat) else {
            return Err(AppError::new("desktop_session", "请先打开对应的会话。"));
        };
        let root = self.root_session(shown)?;
        if session != shown && session != root {
            return Err(AppError::new("desktop_session", "请先打开对应的会话。"));
        }
        crate::library::ensure_session_open(&self.connection, &state, &root)?;
        Ok(root)
    }

    pub fn desktop_session_open(&self, session: &str) -> Result<(), AppError> {
        let state = self.snapshot()?;
        crate::library::ensure_session_open(&self.connection, &state, session)?;
        // 永久删除已经入库、运行时目标尚在清理时，旧授权也立即失效。
        if state
            .chat_draft
            .as_ref()
            .is_some_and(|draft| draft.id == session)
            || crate::library::project_of(&self.connection, &state, session)?.is_some()
        {
            Ok(())
        } else {
            Err(crate::library::session_missing())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_reader_checks_committed_session_archive_during_writes() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("hanaloom.db");
        let mut store = Store::open(&database).unwrap();
        let draft = store
            .apply(crate::Mutation {
                expected_revision: store.snapshot().unwrap().revision,
                command: crate::Command::NewChat { project_id: None },
            })
            .unwrap()
            .chat_draft
            .unwrap();
        let session = &draft.id;
        let pending = store
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        pending
            .execute(
                "UPDATE app_state SET payload=json_set(payload,'$.chatDraft',NULL,'$.sessions',
                 json_array(json_object('id',?1,'title','已归档','projectId','','members',json_array(),'archived',json('true')))) WHERE id=1",
                [session],
            )
            .unwrap();
        let check =
            || Store::read_committed(&database, |reader| reader.desktop_session_open(session));
        check().unwrap();
        pending.commit().unwrap();
        assert_eq!(check().unwrap_err().code, "archived");
    }

    #[test]
    fn committed_session_deletion_discards_window_access() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("hanaloom.db");
        let mut store = Store::open(&database).unwrap();
        let session = crate::Session {
            id: uuid::Uuid::new_v4().to_string(),
            title: "原会话".into(),
            project_id: String::new(),
            members: vec![],
            archived: false,
        };
        let id = session.id.clone();
        let state = crate::Snapshot {
            sessions: vec![session],
            ..Default::default()
        };
        store
            .connection
            .execute(
                "UPDATE app_state SET payload=?1 WHERE id=1",
                [serde_json::to_string(&state).unwrap()],
            )
            .unwrap();
        let check = || Store::read_committed(&database, |reader| reader.desktop_session_open(&id));
        check().unwrap();
        store
            .apply(crate::Mutation {
                expected_revision: state.revision,
                command: crate::Command::DeleteSession {
                    session_id: id.clone(),
                    confirmed_sessions: vec![id.clone()],
                },
            })
            .unwrap();
        assert_eq!(check().unwrap_err().code, "session_missing");
    }
}
