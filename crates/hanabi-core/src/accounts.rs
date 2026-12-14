use crate::{AppError, ModelEntry, Snapshot, Store, storage::storage_error};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const LOCAL_CODEX_ACCOUNT: &str = "codex:login:local";
pub(crate) const SCHEMA: &str =
    "CREATE TABLE IF NOT EXISTS account_quota(id TEXT PRIMARY KEY, payload TEXT NOT NULL);
     CREATE TABLE IF NOT EXISTS linked_quota_account(id TEXT PRIMARY KEY,platform TEXT NOT NULL,name TEXT NOT NULL,plan TEXT NOT NULL,identity_key TEXT NOT NULL);";

/// 个人订阅可跨登录入口辨认。组织账号仅按平台提供的独立标识归并，以保留工作区账单。
pub fn personal_login_key(platform: &str, email: &str, plan: &str) -> String {
    use sha2::{Digest, Sha256};
    if platform == "codex"
        && matches!(
            plan.trim().to_ascii_lowercase().as_str(),
            "free" | "plus" | "pro" | "go"
        )
        && email.contains('@')
    {
        Sha256::digest(email.trim().to_ascii_lowercase().as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    } else {
        String::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct LoginProfile {
    pub id: String,
    pub name: String,
    pub directory: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct AccountSettings {
    pub disabled: Vec<String>,
    pub profiles: Vec<LoginProfile>,
    pub labels: std::collections::BTreeMap<String, AccountLabel>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AccountLabel {
    pub name: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum QuotaState {
    Available,
    Exhausted,
    SignedOut,
    Unknown,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuotaAmount {
    pub label: String,
    pub remaining: String,
    pub unit: String,
    pub resets_at: Option<u32>,
    pub expires_at: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountQuota {
    pub state: QuotaState,
    pub identity: String,
    #[serde(default)]
    pub login_key: Option<String>,
    pub plan: String,
    pub amounts: Vec<QuotaAmount>,
    pub models: Vec<ModelEntry>,
    #[serde(default)]
    pub unavailable_models: Vec<String>,
    pub checked_at: u32,
    pub observed_at: Option<u32>,
    #[serde(default)]
    pub query_failed: bool,
    /// 运行被拒绝时仍保留最近的重查时刻，避免继续展示旧金额。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recheck_at: Option<u32>,
    pub detail: String,
}

impl AccountQuota {
    pub fn new(state: QuotaState, at: u32, detail: &str) -> Self {
        Self {
            state,
            identity: String::new(),
            login_key: None,
            plan: String::new(),
            amounts: vec![],
            models: vec![],
            unavailable_models: vec![],
            checked_at: at,
            query_failed: false,
            recheck_at: None,
            observed_at: matches!(state, QuotaState::Available | QuotaState::Exhausted)
                .then_some(at),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountRow {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub can_query: bool,
    pub monitor_only: bool,
    #[serde(skip)]
    #[ts(skip)]
    pub identity_key: String,
    pub preset_matches: std::collections::BTreeMap<String, crate::ModelPresetMatch>,
    pub quota: Option<AccountQuota>,
}

impl Snapshot {
    pub fn account_exists(&self, id: &str) -> bool {
        id == LOCAL_CODEX_ACCOUNT || self.accounts.profiles.iter().any(|p| p.id == id)
    }
}

impl AccountSettings {
    pub(crate) fn forget(&mut self, id: &str) {
        self.profiles.retain(|p| p.id != id);
        self.disabled.retain(|key| key != id);
        self.labels.remove(id);
    }
}

impl Store {
    pub fn linked_accounts(&self) -> Result<Vec<AccountRow>, AppError> {
        let mut query = self.connection.prepare(
            "SELECT a.id,a.name,a.platform,q.payload,a.plan,a.identity_key FROM linked_quota_account a
             LEFT JOIN account_quota q ON q.id=a.id ORDER BY a.platform,a.name,a.id"
        )?;
        let rows = query.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut result = Vec::new();
        for row in rows {
            let (id, name, platform, raw, plan, identity_key) = row?;
            let mut quota = raw
                .map(|data| serde_json::from_str::<AccountQuota>(&data).map_err(storage_error))
                .transpose()?;
            if let Some(q) = &mut quota
                && q.plan.is_empty()
            {
                q.plan = plan;
            }
            result.push(AccountRow {
                id,
                name,
                platform,
                can_query: true,
                identity_key,
                monitor_only: true,
                preset_matches: Default::default(),
                quota,
            });
        }
        Ok(result)
    }

    /// 每个平台在成功取得完整清单后单独替换。查询失败时保留其原有清单与读数。
    pub fn replace_linked_accounts(
        &mut self,
        platform: &str,
        rows: &[(String, String, String, String)],
    ) -> Result<(), AppError> {
        let tx = self.connection.transaction()?;
        tx.execute(
            "DELETE FROM linked_quota_account WHERE platform=?1",
            [platform],
        )?;
        for (id, name, plan, identity_key) in rows {
            tx.execute(
                "INSERT INTO linked_quota_account(id,platform,name,plan,identity_key) VALUES(?1,?2,?3,?4,?5)",
                rusqlite::params![id, platform, name, plan, identity_key],
            )?;
        }
        tx.execute("DELETE FROM account_quota WHERE id LIKE 'linked:%' AND id NOT IN (SELECT id FROM linked_quota_account)",[])?;
        tx.commit().map_err(storage_error)
    }

    pub fn is_linked_account(&self, id: &str) -> Result<bool, AppError> {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM linked_quota_account WHERE id=?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(storage_error)
    }
    pub fn account_quota(&self, id: &str) -> Result<Option<AccountQuota>, AppError> {
        let data: Option<String> = self
            .connection
            .query_row(
                "SELECT payload FROM account_quota WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        data.map(|v| serde_json::from_str(&v).map_err(storage_error))
            .transpose()
    }

    pub fn record_account_quota(&self, id: &str, report: &AccountQuota) -> Result<(), AppError> {
        let data = serde_json::to_string(report).map_err(storage_error)?;
        self.connection.execute("INSERT INTO account_quota VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",
            rusqlite::params![id, data])?;
        Ok(())
    }
}
