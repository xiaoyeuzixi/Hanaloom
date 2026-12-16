use super::bridge::tool;
use crate::{
    commands::{ApplicationState, with_store},
    integrations,
};
use hanaloom_core::{
    ApiProtocol, AppError, AuthKind, Command, Mutation, SaveProviderInput, Snapshot, Store,
};
use hanaloom_integrations::providers;
use rmcp::model::Tool;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::Manager;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Connection {
    provider_id: String,
    name: String,
    base_url: String,
    protocol: ApiProtocol,
    auth_kind: AuthKind,
    runtime_ids: Option<Vec<String>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CredentialBinding {
    expected_revision: u32,
    connection: Connection,
    api_key: String,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum ServiceAction {
    Inspect {
        provider_id: String,
        #[serde(default)]
        offset: usize,
    },
    References {
        provider_id: String,
    },
    Balance {
        provider_id: String,
        #[serde(default)]
        refresh: bool,
    },
    Save {
        expected_revision: u32,
        connection: Connection,
        no_auth: bool,
    },
    Discover {
        expected_revision: u32,
        provider_id: String,
    },
    AddModel {
        expected_revision: u32,
        provider_id: String,
        model_id: String,
    },
    TestModel {
        provider_id: String,
        model_id: String,
    },
    Assign {
        expected_revision: u32,
        provider_id: String,
        runtime_ids: Vec<String>,
    },
    Remove {
        expected_revision: u32,
        provider_id: String,
    },
}

pub(super) fn balance_definition() -> Tool {
    tool(
        "hanaloom_model_service",
        "inspect 查模型能力与分配，references 查引用，balance 读最近一次余额。服务 ID 见 hanaloom_state 的 models。",
        json!({"type":"object","oneOf":read_actions(false)}),
    )
}

fn read_actions(write: bool) -> Vec<Value> {
    let id = json!({"type":"string","format":"uuid"});
    vec![
        balance_schema(write),
        super::bridge::action_schema(
            "inspect",
            &[
                ("providerId", id.clone()),
                ("offset", json!({"type":"integer","minimum":0})),
            ],
            &["providerId"],
        ),
        super::bridge::action_schema("references", &[("providerId", id)], &["providerId"]),
    ]
}

fn balance_schema(write: bool) -> Value {
    super::bridge::action_schema(
        "balance",
        &[
            ("providerId", json!({"type":"string","format":"uuid"})),
            (
                "refresh",
                if write {
                    json!({"type":"boolean"})
                } else {
                    json!({"const":false})
                },
            ),
        ],
        &["providerId"],
    )
}

pub(super) fn tools() -> [Tool; 2] {
    let provider_id = json!({"type":"string","format":"uuid"});
    let revision = json!({"type":"integer","minimum":0,"maximum":u32::MAX});
    let model_id = json!({"type":"string","minLength":1,"maxLength":512});
    let no_auth = json!({"type":"boolean"});
    let runtimes = json!({"type":"array","maxItems":200,"items":{"type":"string","minLength":1,"maxLength":164}});
    let connection = json!({
        "type":"object","properties":{
            "providerId":provider_id,"name":{"type":"string","minLength":1,"maxLength":80},
            "baseUrl":{"type":"string","minLength":1,"maxLength":2048},
            "protocol":{"enum":["openAiChat","openAiResponses","anthropic","gemini"]},
            "authKind":{"enum":["apiKey","bearer"]},"runtimeIds":runtimes
        },
        "required":["providerId","name","baseUrl","protocol","authKind"],"additionalProperties":false
    });
    let mut actions = read_actions(true);
    for (name, fields) in [
        (
            "save",
            vec![("connection", &connection), ("noAuth", &no_auth)],
        ),
        ("discover", vec![("providerId", &provider_id)]),
        (
            "addModel",
            vec![("providerId", &provider_id), ("modelId", &model_id)],
        ),
        (
            "testModel",
            vec![("providerId", &provider_id), ("modelId", &model_id)],
        ),
        (
            "assign",
            vec![("providerId", &provider_id), ("runtimeIds", &runtimes)],
        ),
        ("remove", vec![("providerId", &provider_id)]),
    ] {
        let mut properties = json!({"action":{"const":name}});
        let mut required = vec!["action"];
        if name != "testModel" {
            properties["expectedRevision"] = revision.clone();
            required.push("expectedRevision");
        }
        for (key, value) in fields {
            properties[key] = value.clone();
            required.push(key);
        }
        actions.push(json!({
            "type":"object","properties":properties,"required":required,"additionalProperties":false
        }));
    }
    [
        tool(
            "hanaloom_model_service",
            "先用 hanaloom_state 的 models 读取 ID 和 revision。inspect 分页查模型能力与分配，references 查服务引用。save 保存连接，discover 获取目录，addModel 添加型号，testModel 真实请求，assign 设置分配，remove 移除服务和分配并保留历史。balance 读取余额，refresh 为 true 时主动查询。",
            json!({"type":"object","oneOf":actions}),
        ),
        tool(
            "hanaloom_credentials_bind",
            "用户已授权提交密钥时，为手动模型服务新建或更换凭据。新服务使用新的 providerId UUID，更新使用已有 ID。连接和可选的 runtimeIds 分配一次保存，回执只返回服务 ID 和 revision。",
            json!({
                "type":"object","properties":{
                    "connection":connection,"expectedRevision":revision,
                    "apiKey":{"type":"string","minLength":1,"maxLength":16384,"writeOnly":true}
                },
                "required":["connection","expectedRevision","apiKey"],"additionalProperties":false
            }),
        ),
    ]
}

pub(super) async fn bind(
    app: &tauri::AppHandle,
    input: CredentialBinding,
) -> Result<Value, AppError> {
    if input.api_key.trim().is_empty() || input.api_key.chars().any(char::is_control) {
        return Err(AppError::new(
            "invalid_credential",
            "请提交有效的 API 密钥。",
        ));
    }
    save(
        app,
        input.expected_revision,
        input.connection,
        false,
        Some(input.api_key),
    )
    .await
}

async fn save(
    app: &tauri::AppHandle,
    expected_revision: u32,
    connection: Connection,
    no_auth: bool,
    api_key: Option<String>,
) -> Result<Value, AppError> {
    update(app, connection.provider_id, move |store, id| {
        providers::save(
            store,
            expected_revision,
            SaveProviderInput {
                id: id.into(),
                name: connection.name,
                base_url: connection.base_url,
                protocol: connection.protocol,
                auth_kind: connection.auth_kind,
                runtime_ids: connection.runtime_ids,
                models: vec![],
                no_auth,
                api_key,
            },
        )
    })
    .await
}

pub(super) async fn operate(
    app: &tauri::AppHandle,
    input: ServiceAction,
) -> Result<Value, AppError> {
    match input {
        ServiceAction::Inspect { provider_id, offset } => {
            with_store(&app.state::<ApplicationState>(), move |store| {
                store.require_external_access()?;
                let snapshot = store.dispatch_snapshot()?;
                let provider = providers::find(&snapshot, &provider_id)?;
                let models = provider.models.iter().skip(offset).take(40).collect::<Vec<_>>();
                let end = offset.saturating_add(models.len());
                let runtimes = snapshot.active_tool_models().filter(|a|a.provider_ids.contains(&provider_id))
                    .map(|a|&a.runtime_id).collect::<Vec<_>>();
                Ok(json!({"revision":snapshot.revision,"providerId":provider.id,"name":provider.name,
                    "protocol":provider.protocol,"authKind":provider.auth_kind,"source":provider.source,
                    "models":models,"runtimeIds":runtimes,"nextOffset":(end<provider.models.len()).then_some(end)}))
            }).await
        }
        ServiceAction::References { provider_id } => {
            with_store(&app.state::<ApplicationState>(), move |store| {
                store.require_external_access()?;
                let snapshot = store.dispatch_snapshot()?;
                providers::find(&snapshot,&provider_id)?;
                Ok(json!({"revision":snapshot.revision,"providerId":provider_id,"references":snapshot.provider_references(&provider_id)}))
            }).await
        }
        ServiceAction::Balance {
            provider_id,
            refresh,
        } => {
            let state = app.state::<ApplicationState>();
            let quota = if refresh {
                let epoch =
                    with_store(&state, |store| store.external_collaboration_epoch(None)).await?;
                let service = app
                    .state::<hanaloom_integrations::chat_service::ChatService>()
                    .inner()
                    .clone();
                let id = provider_id.clone();
                let result = tauri::async_runtime::spawn_blocking(move || {
                    service.external_provider_balance(&id, epoch)
                })
                .await
                .map_err(|_| AppError::new("worker", "余额查询已中断。"))??;
                Some(result)
            } else {
                let id = provider_id.clone();
                with_store(&state, move |store| {
                    store.require_external_access()?;
                    hanaloom_integrations::accounts::cached_provider_balance(store, &id)
                })
                .await?
            };
            Ok(
                json!({"providerId":provider_id,"quota":quota.as_ref().map(super::connections::quota_summary)}),
            )
        }
        ServiceAction::Save {
            expected_revision,
            connection,
            no_auth,
        } => save(app, expected_revision, connection, no_auth, None).await,
        ServiceAction::Discover {
            expected_revision,
            provider_id,
        } => {
            let committed = integrations::discover_service_models(
                app,
                &app.state::<ApplicationState>(),
                expected_revision,
                provider_id.clone(),
                true,
            )
            .await?;
            Ok(receipt(&provider_id, committed.revision))
        }
        ServiceAction::AddModel {
            expected_revision,
            provider_id,
            model_id,
        } => {
            update(app, provider_id, move |store, id| {
                integrations::manual_service(&providers::find(&store.snapshot()?, id)?)?;
                integrations::add_service_model(store, expected_revision, id, &model_id)
            })
            .await
        }
        ServiceAction::TestModel {
            provider_id,
            model_id,
        } => {
            let result = integrations::test_service_model(
                &app.state::<ApplicationState>(),
                provider_id,
                model_id,
                true,
            )
            .await?;
            Ok(json!(result))
        }
        ServiceAction::Assign {
            expected_revision,
            provider_id,
            runtime_ids,
        } => {
            update(app, provider_id, move |store, id| {
                store.apply(Mutation {
                    expected_revision,
                    command: Command::AssignProviderTools {
                        provider_id: id.into(),
                        runtime_ids,
                    },
                })
            })
            .await
        }
        ServiceAction::Remove {
            expected_revision,
            provider_id,
        } => {
            update(app, provider_id, move |store, id| {
                providers::remove(store, expected_revision, id)
            })
            .await
        }
    }
}

async fn update(
    app: &tauri::AppHandle,
    provider_id: String,
    action: impl FnOnce(&mut Store, &str) -> Result<Snapshot, AppError> + Send + 'static,
) -> Result<Value, AppError> {
    let runtime = app.clone();
    with_store(&app.state::<ApplicationState>(), move |store| {
        // 同一次状态锁内校验权限并提交，禁止暂存后绕过全局权限。
        store.require_external_collaboration()?;
        let committed = action(store, &provider_id)?;
        let revision = integrations::publish(&runtime, committed).revision;
        Ok(receipt(&provider_id, revision))
    })
    .await
}

fn receipt(id: &str, revision: u32) -> Value {
    json!({"providerId":id,"revision":revision})
}
