mod balance;
mod codex;
mod linked;
pub use linked::activate as activate_linked_account;
pub use linked::activate_checked as activate_linked_account_checked;

use crate::chat_service::ChatService;
use hanaloom_core::{
    AccountQuota, AccountRow, ApiProtocol, AppError, LOCAL_CODEX_ACCOUNT, Member, PresetMatcher,
    Provider, QuotaState, Snapshot, Store, ToolInstallation,
};
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Codex(PathBuf, Option<ToolInstallation>),
    Api(Provider),
    Linked(String),
}

/// 长任务只保留用量归属所需的原始连接，不持有整份会话和模型目录。
pub(crate) fn run_source(snapshot: &Snapshot, member: &Member) -> Option<(String, Source)> {
    if let Some(login) = member
        .native_model
        .as_ref()
        .filter(|m| m.profile_id.starts_with("codex:login:"))
    {
        return Some((
            login.profile_id.clone(),
            source(snapshot, &login.profile_id).ok()?,
        ));
    }
    let id = &member.model.as_ref()?.provider_id;
    let provider = snapshot
        .providers
        .iter()
        .find(|p| p.id == *id && hanaloom_core::provider_assignable(p))?;
    let connection = Provider {
        id: provider.id.clone(),
        name: provider.name.clone(),
        base_url: provider.base_url.clone(),
        protocol: provider.protocol.clone(),
        auth_kind: provider.auth_kind.clone(),
        credential: provider.credential.clone(),
        models: Vec::new(),
        source: provider.source.clone(),
        tool_catalog_loaded: provider.tool_catalog_loaded,
    };
    Some((id.clone(), Source::Api(connection)))
}

pub(crate) fn now() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32
}

pub(crate) fn quota_error(value: &serde_json::Value) -> bool {
    [
        "/error/code",
        "/error/type",
        "/code",
        "/error/error/code",
        "/codexErrorInfo",
        "/error/codexErrorInfo",
    ]
    .iter()
    .filter_map(|p| value.pointer(p).and_then(|v| v.as_str()))
    .any(|code| {
        matches!(
            code,
            "insufficient_quota"
                | "insufficient_balance"
                | "billing_hard_limit_reached"
                | "usageLimitExceeded"
        )
    }) || ["/error/status", "/statusCode", "/error/statusCode"]
        .iter()
        .any(|p| value.pointer(p).and_then(|v| v.as_u64()) == Some(402))
}

pub(crate) fn login_home(snapshot: &Snapshot, id: &str) -> Result<PathBuf, AppError> {
    if id == LOCAL_CODEX_ACCOUNT {
        return std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .map(Ok)
            .unwrap_or_else(|| crate::native::user_home().map(|p| p.join(".codex")));
    }
    snapshot
        .accounts
        .profiles
        .iter()
        .find(|p| p.id == id)
        .map(|p| PathBuf::from(&p.directory))
        .ok_or_else(|| AppError::new("account_missing", "登录账号已移除，请在会话中重新选择。"))
}

fn source(snapshot: &Snapshot, id: &str) -> Result<Source, AppError> {
    if linked::parts(id).is_some() {
        return Ok(Source::Linked(id.into()));
    }
    if id.starts_with("codex:login:") {
        Ok(Source::Codex(
            login_home(snapshot, id)?,
            crate::tool_lifecycle::preferred_tool(snapshot, "codex").cloned(),
        ))
    } else {
        manual_balance_provider(snapshot, id).map(Source::Api)
    }
}

fn manual_balance_provider(snapshot: &Snapshot, id: &str) -> Result<Provider, AppError> {
    let failure = || AppError::new("provider_origin", "请选择手动添加的模型服务。");
    if id.starts_with("codex:login:") || linked::parts(id).is_some() {
        return Err(failure());
    }
    let provider = crate::providers::find(snapshot, id)?;
    hanaloom_core::provider_assignable(&provider)
        .then_some(provider)
        .ok_or_else(failure)
}

pub fn cached_provider_balance(store: &Store, id: &str) -> Result<Option<AccountQuota>, AppError> {
    manual_balance_provider(&store.snapshot()?, id)?;
    store.account_quota(id)
}

impl Source {
    fn same_connection(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Api(a), Self::Api(b)) => {
                a.base_url == b.base_url
                    && a.protocol == b.protocol
                    && a.auth_kind == b.auth_kind
                    && a.credential == b.credential
            }
            _ => self == other,
        }
    }

    fn query(&self, at: u32, force: bool) -> Result<AccountQuota, AppError> {
        match self {
            Self::Codex(home, Some(tool)) => codex::read(tool, home, at),
            Self::Linked(id) => linked::query(id, force, at),
            Self::Codex(_, None) => Ok(AccountQuota::new(
                QuotaState::Unsupported,
                at,
                "请先在 Agent 工具中安装 Codex。",
            )),
            Self::Api(provider) => match balance::endpoint(provider) {
                Some((format, url)) => balance::query(provider, format, url, at),
                None => Ok(AccountQuota::new(
                    QuotaState::Unsupported,
                    at,
                    "此服务未提供已配置的额度接口。",
                )),
            },
        }
    }
}

pub(crate) fn label<'a>(snapshot: &'a Snapshot, id: &str) -> &'a str {
    if let Some(label) = snapshot
        .accounts
        .labels
        .get(id)
        .filter(|l| !l.name.is_empty())
    {
        return &label.name;
    }
    if id == LOCAL_CODEX_ACCOUNT {
        return "Codex 本机登录";
    }
    snapshot
        .accounts
        .profiles
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.name.as_str())
        .or_else(|| {
            snapshot
                .providers
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.as_str())
        })
        .unwrap_or("账号")
}

pub fn list(store: &Store) -> Result<Vec<AccountRow>, AppError> {
    let snapshot = store.snapshot()?;
    let matcher = PresetMatcher::native(&ApiProtocol::OpenAiResponses, snapshot.catalog_entries());
    let mut result = Vec::new();
    let mut identities = std::collections::HashSet::new();
    let mut folders = std::collections::HashSet::new();
    for id in std::iter::once(LOCAL_CODEX_ACCOUNT)
        .chain(snapshot.accounts.profiles.iter().map(|p| p.id.as_str()))
    {
        let Some(q) = store.account_quota(id)? else {
            continue;
        };
        let Some(key) = &q.login_key else { continue };
        let folder = login_home(&snapshot, id)?;
        if !folders.insert(folder.canonicalize().unwrap_or(folder))
            || (!key.is_empty() && !identities.insert(key.clone()))
        {
            continue;
        }
        let name = if id == LOCAL_CODEX_ACCOUNT
            && !q.identity.is_empty()
            && snapshot
                .accounts
                .labels
                .get(id)
                .is_none_or(|l| l.name.is_empty())
        {
            q.identity.clone()
        } else {
            label(&snapshot, id).to_string()
        };
        result.push(AccountRow {
            id: id.into(),
            name,
            platform: "Codex".into(),
            can_query: true,
            monitor_only: false,
            identity_key: key.clone(),
            preset_matches: matcher.project(&q.models),
            quota: Some(q),
        });
    }
    for mut row in store.linked_accounts()? {
        if !identities.insert(row.identity_key.clone()) {
            continue;
        }
        if let Some(label) = snapshot
            .accounts
            .labels
            .get(&row.id)
            .filter(|l| !l.name.is_empty())
        {
            row.name.clone_from(&label.name);
        }
        result.push(row);
    }
    Ok(result)
}

fn fresh(q: &AccountQuota, at: u32) -> bool {
    let ttl = if q.state == QuotaState::Unknown {
        15
    } else {
        60
    };
    at.saturating_sub(q.checked_at) < ttl
        && q.checked_at <= at
        && !crossed_boundary(q, q.checked_at, at)
}

fn crossed_boundary(q: &AccountQuota, from: u32, at: u32) -> bool {
    boundaries(q).any(|change| from < change && change <= at)
}

fn boundaries(q: &AccountQuota) -> impl Iterator<Item = u32> + '_ {
    q.amounts
        .iter()
        .flat_map(|a| [a.resets_at, a.expires_at])
        .flatten()
        .chain(q.recheck_at)
}

fn check_observation(q: &mut AccountQuota, cached: Option<&AccountQuota>, at: u32) {
    if !matches!(q.state, QuotaState::Available | QuotaState::Exhausted) {
        return;
    }
    let observation = q.observed_at.unwrap_or(0);
    if crossed_boundary(q, observation, at)
        || cached.is_some_and(|old| crossed_boundary(old, observation, at))
    {
        q.state = QuotaState::Unknown;
        q.detail = "额度周期已变化，等待服务返回新的读数。".into();
    }
}

impl ChatService {
    pub fn sync_logins(&self, force: bool) -> Result<String, AppError> {
        self.sync_logins_checked(force, None)
    }

    /// 外部刷新和桌面手动同步读取同一份账号清单，撤权后不再提交后续平台的结果。
    pub fn sync_logins_checked(&self, force: bool, epoch: Option<u64>) -> Result<String, AppError> {
        let snapshot = self.with_store(|s| s.snapshot())?;
        for id in std::iter::once(LOCAL_CODEX_ACCOUNT)
            .chain(snapshot.accounts.profiles.iter().map(|p| p.id.as_str()))
        {
            self.refresh_account_checked(id, force, epoch)?;
        }
        if linked::available() {
            return linked::sync(self, epoch);
        }
        let count = self.with_store(|s| Ok(list(s)?.len()))?;
        Ok(format!("已识别 {count} 个登录账号。"))
    }

    pub fn login_quota(&self, id: &str, force: bool) -> Result<AccountQuota, AppError> {
        if !id.starts_with("codex:login:") && linked::parts(id).is_none() {
            return Err(AppError::new("account_missing", "请选择 Agent 登录账号。"));
        }
        self.refresh_account(id, force)
    }

    pub fn external_login_quota(&self, id: &str, epoch: u64) -> Result<AccountQuota, AppError> {
        if !id.starts_with("codex:login:") && linked::parts(id).is_none() {
            return Err(AppError::new("account_missing", "请选择 Agent 登录账号。"));
        }
        self.refresh_account_checked(id, true, Some(epoch))
    }

    pub fn provider_balance(&self, id: &str, force: bool) -> Result<AccountQuota, AppError> {
        self.require_manual_service(id)?;
        self.refresh_account(id, force)
    }

    pub fn external_provider_balance(
        &self,
        id: &str,
        epoch: u64,
    ) -> Result<AccountQuota, AppError> {
        self.require_manual_service(id)?;
        self.refresh_account_checked(id, true, Some(epoch))
    }

    fn require_manual_service(&self, id: &str) -> Result<(), AppError> {
        self.with_store(|store| manual_balance_provider(&store.snapshot()?, id).map(|_| ()))
    }

    pub(crate) fn mark_exhausted(&self, id: &str, src: &Source) -> Result<(), AppError> {
        let changed = self.with_store(|store| {
            if !source(&store.snapshot()?, id).is_ok_and(|current| src.same_connection(&current)) {
                return Ok(false);
            }
            let at = now();
            let mut report = store
                .account_quota(id)?
                .unwrap_or_else(|| AccountQuota::new(QuotaState::Exhausted, at, ""));
            report.state = QuotaState::Exhausted;
            report.checked_at = at;
            report.query_failed = false;
            report.observed_at = Some(at);
            let next = boundaries(&report).filter(|t| *t > at).min();
            report.recheck_at = next;
            report.amounts.clear();
            report.detail = "模型服务已确认额度不足。".into();
            store.record_account_quota(id, &report)?;
            Ok(true)
        })?;
        if changed {
            (self.accounts_changed)(matches!(src, Source::Api(_)).then_some(id));
        }
        Ok(())
    }
    pub fn add_login(
        &self,
        root: &std::path::Path,
        name: &str,
        revision: u32,
    ) -> Result<Snapshot, AppError> {
        self.add_login_checked(root, name, revision, None)
    }

    /// 调用方只能请求打开官方登录，交互和登录材料始终留在本机。
    pub fn add_login_checked(
        &self,
        root: &std::path::Path,
        name: &str,
        revision: u32,
        epoch: Option<u64>,
    ) -> Result<Snapshot, AppError> {
        if name.trim().is_empty() || name.chars().count() > 80 {
            return Err(AppError::new(
                "invalid_account",
                "请填写账号名称（最多 80 字）。",
            ));
        }
        let tool = self.with_store(|s| {
            if epoch.is_some() {
                s.external_collaboration_epoch(epoch)?;
            }
            let state = s.dispatch_snapshot()?;
            if state.revision != revision {
                return Err(AppError::new(
                    "conflict",
                    "账号配置已更新，请核对后再登录。",
                ));
            }
            crate::tool_lifecycle::preferred_tool(&state, "codex")
                .cloned()
                .ok_or_else(|| AppError::new("install_required", "请先安装 Codex。"))
        })?;
        let uuid = uuid::Uuid::new_v4();
        let home = root.join("accounts").join(uuid.to_string());
        std::fs::create_dir_all(&home)
            .map_err(|_| AppError::new("account_directory", "无法创建独立登录目录。"))?;
        let id = format!("codex:login:{uuid}");
        let mut command = codex::program(&tool)?;
        command
            .arg("login")
            .env("CODEX_HOME", &home)
            .current_dir(&home);
        let mut child = command
            .spawn()
            .map_err(|_| AppError::new("account_login", "无法启动官方登录。"))?;
        let guard = crate::process_guard::ProcessGuard::attach(&child).inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })?;
        let snapshot = self.with_store(|s| {
            if epoch.is_some() {
                s.external_collaboration_epoch(epoch)?;
            }
            s.apply(hanaloom_core::Mutation {
                expected_revision: revision,
                command: hanaloom_core::Command::SaveLoginProfile {
                    profile: hanaloom_core::LoginProfile {
                        id: id.clone(),
                        name: name.trim().into(),
                        directory: home.to_string_lossy().into_owned(),
                    },
                },
            })
        });
        if snapshot.is_err() {
            drop(guard);
            let _ = child.kill();
            let _ = child.wait();
            return snapshot;
        }
        let service = self.clone();
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
            while std::time::Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            drop(guard);
            let _ = child.kill();
            let _ = child.wait();
            let _ = service.refresh_account_checked(&id, true, epoch);
        });
        snapshot
    }

    /// 相同账号共享一次检查。读取远端时不占用数据库锁，也不阻塞其他账号。
    pub fn refresh_account(&self, id: &str, force: bool) -> Result<AccountQuota, AppError> {
        self.refresh_account_checked(id, force, None)
    }

    fn refresh_account_checked(
        &self,
        id: &str,
        force: bool,
        external_epoch: Option<u64>,
    ) -> Result<AccountQuota, AppError> {
        let gate = {
            let mut gates = self
                .account_checks
                .lock()
                .map_err(|_| AppError::new("state", "账号服务暂不可用。"))?;
            gates.retain(|_, v| v.strong_count() > 0);
            let gate = gates
                .get(id)
                .and_then(std::sync::Weak::upgrade)
                .unwrap_or_default();
            gates.insert(id.to_owned(), std::sync::Arc::downgrade(&gate));
            gate
        };
        let (_guard, joined) = match gate.try_lock() {
            Ok(guard) => (guard, false),
            Err(std::sync::TryLockError::WouldBlock) => (
                gate.lock()
                    .map_err(|_| AppError::new("state", "额度查询被中断。"))?,
                true,
            ),
            Err(_) => return Err(AppError::new("state", "额度查询被中断。")),
        };
        let (src, cached) = self.with_store(|s| {
            if external_epoch.is_some() {
                s.external_collaboration_epoch(external_epoch)?;
            }
            if linked::parts(id).is_some() && !s.is_linked_account(id)? {
                return Err(AppError::new("account_missing", "此账号已移除。"));
            }
            Ok((source(&s.snapshot()?, id)?, s.account_quota(id)?))
        })?;
        if let Some(q) = &cached
            && (!force || joined)
            && fresh(q, now())
        {
            return Ok(q.clone());
        }
        let at = now();
        let boundary = cached
            .as_ref()
            .is_some_and(|q| crossed_boundary(q, q.observed_at.unwrap_or(q.checked_at), at));
        let mut output = src.query(at, force || boundary).unwrap_or_else(|e| {
            let mut report = AccountQuota::new(QuotaState::Unknown, now(), &e.message);
            report.query_failed = true;
            report
        });
        check_observation(&mut output, cached.as_ref(), now());
        if output.state == QuotaState::Unknown
            && let Some(old) = &cached
            && (output.login_key.is_none() || output.login_key == old.login_key)
        {
            if output.login_key.is_none() && old.login_key.is_some() {
                output.login_key.clone_from(&old.login_key);
                output.identity.clone_from(&old.identity);
                output.plan.clone_from(&old.plan);
            }
            if output.amounts.is_empty() {
                output.amounts.clone_from(&old.amounts);
                output.observed_at = old.observed_at;
                output.recheck_at = old.recheck_at;
            }
            if output.models.is_empty() {
                output.models.clone_from(&old.models);
            }
        }
        let report = self.with_store(|store| {
            if external_epoch.is_some() {
                store.external_collaboration_epoch(external_epoch)?;
            }
            if !src.same_connection(&source(&store.snapshot()?, id)?)
                || (matches!(src, Source::Linked(_)) && !store.is_linked_account(id)?)
            {
                return Err(AppError::new(
                    "conflict",
                    "查询期间账号配置已变化，请刷新。",
                ));
            }
            // 查询期间运行可能已收到账单拒绝，晚到的旧读数不能覆盖这次判定。
            if let Some(current) = store.account_quota(id)?
                && cached.as_ref() != Some(&current)
            {
                return Ok(current);
            }
            store.record_account_quota(id, &output)?;
            Ok(output)
        })?;
        (self.accounts_changed)(matches!(src, Source::Api(_)).then_some(id));
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reset_and_expiry_require_a_reading_from_the_new_period() {
        for expiry in [false, true] {
            let mut before = AccountQuota::new(QuotaState::Exhausted, 100, "");
            before.amounts.push(hanaloom_core::QuotaAmount {
                label: "额度".into(),
                remaining: "0".into(),
                unit: "积分".into(),
                resets_at: (!expiry).then_some(110),
                expires_at: expiry.then_some(110),
            });
            assert!(fresh(&before, 109));
            assert!(!fresh(&before, 110));
            let mut stale = before.clone();
            stale.state = QuotaState::Available;
            stale.checked_at = 110;
            check_observation(&mut stale, Some(&before), 110);
            assert_eq!(stale.state, QuotaState::Unknown);
            assert_eq!(stale.observed_at, Some(100));
            assert!(fresh(&stale, 111));
            assert!(!fresh(&stale, 125));
            for state in [QuotaState::Exhausted, QuotaState::Available] {
                let mut new = AccountQuota::new(state, 110, "");
                check_observation(&mut new, Some(&before), 110);
                assert_eq!(new.state, state);
            }
        }
    }

    #[test]
    fn ordinary_throttling_and_assistant_text_do_not_mark_an_account_empty() {
        assert!(!quota_error(
            &json!({"error":{"code":"rate_limit_exceeded","status":429}})
        ));
        assert!(!quota_error(
            &json!({"message":"insufficient_quota HTTP 402"})
        ));
        assert!(quota_error(&json!({"error":{"code":"insufficient_quota"}})));
        assert!(quota_error(&json!({"error":{"status":402}})));
    }
}
