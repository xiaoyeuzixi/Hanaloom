use super::bridge::{action_schema as action, tool};
use crate::{
    commands::{ApplicationState, publish_mutation, with_store},
    integrations::{NativeModels, save_native_models},
};
use hanaloom_core::{
    AccountLabel, AppError, Command, CredentialRef, LoginProfile, ModelEntry, Mutation,
    NativeProfile, Provider,
};
use hanaloom_integrations::{accounts, chat_service::ChatService};
use rmcp::model::Tool;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::Manager;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum NativeSource {
    Local,
    Tool,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum NativeAction {
    List {
        runtime_id: Option<String>,
        #[serde(default)]
        offset: usize,
    },
    Inspect {
        native_id: String,
        #[serde(default)]
        offset: usize,
    },
    Import {
        native_id: String,
        expected_revision: u32,
        source: Option<NativeSource>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum AccountAction {
    Sync,
    Login {
        name: String,
        expected_revision: u32,
    },
    Activate {
        id: String,
    },
    List {
        #[serde(default)]
        offset: usize,
    },
    Profiles {
        #[serde(default)]
        offset: usize,
    },
    Refresh {
        id: String,
    },
    SetEnabled {
        id: String,
        enabled: bool,
        expected_revision: u32,
    },
    SetLabel {
        id: String,
        label: AccountLabel,
        expected_revision: u32,
    },
    AddProfile {
        id: uuid::Uuid,
        name: String,
        directory: String,
        expected_revision: u32,
    },
    RemoveProfile {
        id: String,
        confirmed: bool,
        expected_revision: u32,
    },
}

pub(super) fn definitions(write: bool) -> [Tool; 2] {
    let id = json!({"type":"string","minLength":1,"maxLength":512});
    let offset = json!({"type":"integer","minimum":0});
    let revision = json!({"type":"integer","minimum":0,"maximum":u32::MAX});
    let enabled = json!({"type":"boolean"});
    let mut native = vec![
        action(
            "list",
            &[("runtimeId", id.clone()), ("offset", offset.clone())],
            &[],
        ),
        action(
            "inspect",
            &[("nativeId", id.clone()), ("offset", offset.clone())],
            &["nativeId"],
        ),
    ];
    let mut login = vec![
        action("list", &[("offset", offset.clone())], &[]),
        action("profiles", &[("offset", offset)], &[]),
    ];
    if write {
        native.push(action(
            "import",
            &[
                ("nativeId", id.clone()),
                ("expectedRevision", revision.clone()),
                ("source", json!({"enum":["local","tool"]})),
            ],
            &["nativeId", "expectedRevision"],
        ));
        login.extend([
            action("sync",&[],&[]),
            action("login",&[("name",json!({"type":"string","minLength":1,"maxLength":80})),("expectedRevision",revision.clone())],&["name","expectedRevision"]),
            action("activate",&[("id",id.clone())],&["id"]),
            action("refresh", &[("id",id.clone())], &["id"]),
            action("setEnabled", &[("id",id.clone()),("enabled",enabled.clone()),("expectedRevision",revision.clone())],
                &["id","enabled","expectedRevision"]),
            action("setLabel", &[("id",id.clone()),("label",json!({"type":"object","properties":{
                "name":{"type":"string","maxLength":80},"tags":{"type":"array","maxItems":12,"items":{"type":"string","maxLength":32}}
            },"required":["name","tags"],"additionalProperties":false})),("expectedRevision",revision.clone())],
                &["id","label","expectedRevision"]),
            action("addProfile", &[("id",json!({"type":"string","format":"uuid"})),("name",json!({"type":"string","minLength":1,"maxLength":80})),
                ("directory",json!({"type":"string","minLength":1})),("expectedRevision",revision.clone())],
                &["id","name","directory","expectedRevision"]),
            action("removeProfile", &[("id",id),("confirmed",json!({"const":true})),("expectedRevision",revision)],
                &["id","confirmed","expectedRevision"]),
        ]);
    }
    [
        tool(
            "hanaloom_native_models",
            if write {
                "列出 Agent 已配置的模型来源，inspect 分页读取某个来源的可选型号。import 用 nativeId 和 revision 引用原工具配置；source 可选 local（配置文件）或 tool（Codex 工具目录）。无需提交凭据。"
            } else {
                "分页查看 Agent 已配置的来源与模型。回执只包含来源标识、模型及所属工具。"
            },
            json!({"type":"object","oneOf":native}),
        ),
        tool(
            "hanaloom_accounts",
            if write {
                "list 查看账号和额度，profiles 查绑定。sync 同步清单，refresh 刷新额度，login 请求打开官方登录供用户操作，activate 切换原工具的关联账号。可编辑标签、启停和增删登录目录引用。手动服务余额见 hanaloom_model_service。"
            } else {
                "分页查看已识别的 Agent 登录账号、额度和本机登录目录绑定的名称。"
            },
            json!({"type":"object","oneOf":login}),
        ),
    ]
}

pub(super) async fn native_models(
    app: &tauri::AppHandle,
    input: NativeAction,
) -> Result<Value, AppError> {
    let state = app.state::<ApplicationState>();
    if let NativeAction::Import {
        native_id,
        expected_revision,
        source,
    } = input
    {
        let source = match source.unwrap_or(NativeSource::Local) {
            NativeSource::Local => NativeModels::Import,
            NativeSource::Tool => NativeModels::Tool,
        };
        let saved = save_native_models(
            app,
            &state,
            expected_revision,
            native_id.clone(),
            source,
            true,
        )
        .await?;
        let provider = saved
            .providers
            .iter()
            .find(|p| matches!(&p.credential, CredentialRef::Native { id } if id == &native_id))
            .ok_or_else(|| AppError::new("native_missing", "未找到此配置的模型目录。"))?;
        return Ok(
            json!({"nativeId":native_id,"providerId":provider.id,"modelCount":provider.models.len(),"revision":saved.revision}),
        );
    }
    with_store(&state, |store| store.require_external_access()).await?;
    let scanned = tauri::async_runtime::spawn_blocking(|| {
        let mut profiles: Vec<_> = hanaloom_integrations::native::scan()
            .profiles
            .into_iter()
            .map(|mut candidate| {
                candidate.public.model = candidate.current_model;
                candidate.public
            })
            .collect();
        profiles.sort_by(|a, b| a.id.cmp(&b.id));
        profiles
    })
    .await
    .map_err(|_| AppError::new("worker", "读取工具配置失败。"))?;
    with_store(&state, move |store| {
        store.require_external_access()?;
        let snapshot = store.snapshot()?;
        let imported = |profile: &NativeProfile| snapshot.providers.iter().find(|p| {
            matches!(&p.credential, CredentialRef::Native { id } if id == &profile.id)
        });
        match input {
            NativeAction::List { runtime_id, offset } => {
                let mut filtered = scanned.iter().filter(|p| runtime_id.as_ref().is_none_or(|id| id == &p.runtime_id)).skip(offset);
                let page: Vec<_> = filtered.by_ref().take(20).map(|profile| {
                    let provider = imported(profile);
                    native_summary(profile, provider, native_catalog(profile, provider).len())
                }).collect();
                let end = offset.saturating_add(page.len());
                Ok(json!({"profiles":page,"nextOffset":filtered.next().is_some().then_some(end),"revision":snapshot.revision}))
            }
            NativeAction::Inspect { native_id, offset } => {
                let profile = scanned.iter().find(|p| p.id == native_id)
                    .ok_or_else(|| AppError::new("native_missing", "未找到此工具配置，请重新扫描。"))?;
                let provider = imported(profile);
                let catalog = native_catalog(profile, provider);
                let models: Vec<_> = catalog.values().skip(offset).take(40).collect();
                let end = offset.saturating_add(models.len());
                Ok(json!({"profile":native_summary(profile,provider,catalog.len()),"models":models,
                    "nextOffset":(end < catalog.len()).then_some(end),"revision":snapshot.revision}))
            }
            NativeAction::Import { .. } => unreachable!("导入由共同目录服务处理"),
        }
    }).await
}

fn native_catalog<'a>(
    profile: &'a NativeProfile,
    provider: Option<&'a Provider>,
) -> std::collections::BTreeMap<&'a str, &'a ModelEntry> {
    // 与模型选择器使用同一范围，工具目录的能力声明优先于配置文件中的同名条目。
    profile
        .models
        .iter()
        .chain(
            provider
                .into_iter()
                .flat_map(|p| &p.models)
                .filter(|model| model.source == "native"),
        )
        .map(|model| (model.id.as_str(), model))
        .collect()
}

fn native_summary(profile: &NativeProfile, provider: Option<&Provider>, count: usize) -> Value {
    json!({"id":profile.id,"runtimeId":profile.runtime_id,"name":profile.name,
        "protocol":profile.protocol,"model":profile.model,"modelCount":count,
        "importable":profile.importable,"providerId":provider.map(|p| &p.id)})
}

pub(super) fn quota_summary(quota: &hanaloom_core::AccountQuota) -> Value {
    json!({"state":quota.state,"plan":quota.plan,"amounts":quota.amounts,"checkedAt":quota.checked_at,
        "observedAt":quota.observed_at,"queryFailed":quota.query_failed,"recheckAt":quota.recheck_at,
        "unavailableModels":quota.unavailable_models})
}

pub(super) async fn account(
    app: &tauri::AppHandle,
    input: AccountAction,
) -> Result<Value, AppError> {
    let state = app.state::<ApplicationState>();
    if matches!(
        input,
        AccountAction::Sync | AccountAction::Activate { .. } | AccountAction::Login { .. }
    ) {
        let epoch = with_store(&state, |s| s.external_collaboration_epoch(None)).await?;
        let service = app.state::<ChatService>().inner().clone();
        let directory = app.state::<crate::tools::ToolState>().directory.clone();
        let handle = app.clone();
        return tauri::async_runtime::spawn_blocking(move || match input {
            AccountAction::Sync => Ok(json!({"message":service.sync_logins_checked(true,Some(epoch))?})),
            AccountAction::Activate {id} => Ok(json!({"id":id,"message":accounts::activate_linked_account_checked(&service,&id,Some(epoch))?})),
            AccountAction::Login {name,expected_revision} => {
                let snapshot=service.add_login_checked(&directory,&name,expected_revision,Some(epoch))?;
                let revision = crate::integrations::publish(&handle, snapshot).revision;
                Ok(json!({"revision":revision,"awaitingUserLogin":true}))
            }
            _=>unreachable!(),
        }).await.map_err(|_| AppError::new("worker","账号操作已中断，请刷新清单核对。"))?;
    }
    if let AccountAction::Refresh { id } = input {
        let epoch = with_store(&state, |store| store.external_collaboration_epoch(None)).await?;
        let service = app.state::<ChatService>().inner().clone();
        let account_id = id.clone();
        let quota = tauri::async_runtime::spawn_blocking(move || {
            service.external_login_quota(&account_id, epoch)
        })
        .await
        .map_err(|_| AppError::new("worker", "额度查询已中断。"))??;
        return Ok(json!({"id":id,"quota":quota_summary(&quota)}));
    }
    let runtime = app.clone();
    with_store(&state, move |store| {
        if matches!(input, AccountAction::List { .. } | AccountAction::Profiles { .. }) {
            store.require_external_access()?;
        } else {
            store.require_external_collaboration()?;
        }
        let (id, expected_revision, command) = match input {
            AccountAction::List { offset } => {
                let snapshot = store.snapshot()?;
                let rows = accounts::list(store)?;
                let page: Vec<_> = rows.iter().skip(offset).take(20).map(|row| {
                    json!({"id":row.id,"name":row.name,"platform":row.platform,"canQuery":row.can_query,
                        "monitorOnly":row.monitor_only,"enabled":!snapshot.accounts.disabled.contains(&row.id),
                        "label":snapshot.accounts.labels.get(&row.id),"quota":row.quota.as_ref().map(quota_summary)})
                }).collect();
                let end = offset.saturating_add(page.len());
                return Ok(json!({"accounts":page,
                    "nextOffset":(end < rows.len()).then_some(end),"revision":snapshot.revision}));
            }
            AccountAction::Profiles { offset } => {
                let snapshot = store.snapshot()?;
                let profiles: Vec<_> = snapshot.accounts.profiles.iter().skip(offset).take(20)
                    .map(|profile| json!({"id":profile.id,"name":profile.name})).collect();
                let end = offset.saturating_add(profiles.len());
                return Ok(json!({"profiles":profiles,"nextOffset":(end < snapshot.accounts.profiles.len()).then_some(end),"revision":snapshot.revision}));
            }
            AccountAction::SetEnabled { id, enabled, expected_revision } => (
                Some(id.clone()), expected_revision, Command::SetAccountEnabled { id, enabled },
            ),
            AccountAction::SetLabel { id, label, expected_revision } => (
                Some(id.clone()), expected_revision, Command::SetAccountLabel { id, label },
            ),
            AccountAction::AddProfile { id, name, directory, expected_revision } => {
                let id = format!("codex:login:{id}");
                if store.snapshot()?.account_exists(&id) {
                    return Err(AppError::new("duplicate_account", "此登录目录编号已使用。"));
                }
                (Some(id.clone()),expected_revision,Command::SaveLoginProfile { profile: LoginProfile { id, name, directory } })
            }
            AccountAction::RemoveProfile { id, confirmed, expected_revision } => {
                if !confirmed {
                    return Err(AppError::new("confirmation_required", "请先确认移除登录目录绑定。"));
                }
                (Some(id.clone()),expected_revision,Command::RemoveLoginProfile { id })
            }
            AccountAction::Refresh { .. } | AccountAction::Sync | AccountAction::Login {..} | AccountAction::Activate {..} => unreachable!("账号服务在后台执行"),
        };
        let saved = store.apply(Mutation { expected_revision, command })?;
        publish_mutation(&runtime, saved.revision, Vec::new());
        Ok(json!({"id":id,"revision":saved.revision}))
    }).await
}
