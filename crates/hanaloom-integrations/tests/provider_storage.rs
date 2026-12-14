use hanaloom_core::*;
use hanaloom_integrations::chat_service::ChatService;
use hanaloom_integrations::providers;

fn input(id: String) -> SaveProviderInput {
    SaveProviderInput {
        id,
        name: "本地测试".into(),
        base_url: "http://127.0.0.1:12345/v1".into(),
        protocol: ApiProtocol::OpenAiChat,
        api_key: None,
        no_auth: true,
        auth_kind: AuthKind::ApiKey,
        runtime_ids: None,
        models: vec![],
    }
}

#[tokio::test]
async fn provider_balance_drops_a_reply_after_permission_is_revoked_and_granted_again() {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
        time::timeout,
    };

    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::open(&temp.path().join("quota.db")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let mut settings = input(id.clone());
    settings.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    providers::save(&mut store, 0, settings).unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let epoch = store.external_collaboration_epoch(None).unwrap();
    let before = AccountQuota::new(QuotaState::Unknown, 1, "原来的读数");
    store.record_account_quota(&id, &before).unwrap();
    let shared = Arc::new(Mutex::new(Ok(store)));
    let service = ChatService::new(shared.clone(), temp.path().to_owned());
    let response_id = id.clone();
    let pending =
        tokio::task::spawn_blocking(move || service.external_provider_balance(&response_id, epoch));

    // 接到真实请求后再改变授权，确保命中收到响应前的撤权窗口。
    let (socket, _) = timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = BufReader::new(socket);
    let mut line = String::new();
    timeout(Duration::from_secs(5), async {
        socket.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("GET /v1/usage "));
        loop {
            line.clear();
            if socket.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                break;
            }
        }
    })
    .await
    .unwrap();
    {
        let mut locked = shared.lock().unwrap();
        let store = locked.as_mut().unwrap();
        store
            .set_external_mcp_access(ExternalMcpAccess::ReadOnly)
            .unwrap();
        store
            .set_external_mcp_access(ExternalMcpAccess::Collaborate)
            .unwrap();
    }
    let body = r#"{"balance":"12.5","unit":"CNY"}"#;
    socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    assert_eq!(pending.await.unwrap().unwrap_err().code, "mcp_access");
    assert_eq!(
        shared
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .account_quota(&id)
            .unwrap(),
        Some(before)
    );
}

#[test]
fn tool_catalog_completion_survives_restart_even_when_empty_and_reads_legacy_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.db");
    let old = serde_json::json!({
        "id":uuid::Uuid::new_v4().to_string(), "name":"目录验收",
        "baseUrl":"https://fixture.invalid/v1", "protocol":"openAiResponses",
        "authKind":"bearer", "credential":{"kind":"native","id":"codex:fixture"},
        "models":[], "source":"native"
    });
    let mut provider: Provider = serde_json::from_value(old).unwrap();
    assert!(!provider.tool_catalog_loaded);
    provider.tool_catalog_loaded = true;
    let mut store = Store::open(&path).unwrap();
    store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SaveProvider {
                provider,
                runtime_ids: None,
            },
        })
        .unwrap();
    drop(store);
    let state = Store::open(&path).unwrap().snapshot().unwrap();
    assert!(state.providers[0].tool_catalog_loaded);
    assert!(state.providers[0].models.is_empty());
}

#[test]
fn manual_save_preserves_reused_connections_and_requires_auth_when_enabled() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::open(&temp.path().join("app.db")).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let native: Provider = serde_json::from_value(serde_json::json!({
        "id": id, "name": "原工具连接", "baseUrl":"https://example.invalid/v1",
        "protocol":"openAiChat", "authKind":"apiKey",
        "credential":{"kind":"native","id":"codex:fixture"},
        "models":[], "source":"native"
    }))
    .unwrap();
    store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SaveProvider {
                provider: native.clone(),
                runtime_ids: None,
            },
        })
        .unwrap();
    assert_eq!(
        providers::save(&mut store, 1, input(id.clone()))
            .unwrap_err()
            .code,
        "native_readonly"
    );
    assert_eq!(
        providers::remove(&mut store, 1, &id).unwrap_err().code,
        "native_readonly"
    );
    let mut replacement = input(id);
    replacement.no_auth = false;
    replacement.api_key = Some("synthetic-key".into());
    assert_eq!(
        providers::save(&mut store, 1, replacement)
            .unwrap_err()
            .code,
        "native_readonly"
    );
    assert_eq!(store.snapshot().unwrap().providers, [native]);

    let id = uuid::Uuid::new_v4().to_string();
    let saved = providers::save(&mut store, 1, input(id.clone())).unwrap();
    let mut secured = input(id);
    secured.no_auth = false;
    assert_eq!(
        providers::save(&mut store, saved.revision, secured)
            .unwrap_err()
            .code,
        "credential_required"
    );
    assert_eq!(store.snapshot().unwrap().revision, saved.revision);
}

#[test]
fn removal_preserves_history_and_allows_replacing_models_one_member_at_a_time() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::open(&temp.path().join("app.db")).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    providers::save(&mut store, 0, input(id.clone())).unwrap();
    providers::add_models(
        &mut store,
        1,
        &id,
        vec![ModelEntry {
            id: "fixture".into(),
            name: "fixture".into(),
            source: "manual".into(),
            capabilities: Default::default(),
        }],
    )
    .unwrap();
    let member = Member {
        mcp_ids: None,
        bindings: Vec::new(),
        id: uuid::Uuid::new_v4().to_string(),
        name: "助手".into(),
        runtime: RuntimeKind("openCode".into()),
        prompt: String::new(),
        reasoning: ReasoningEffort::OfficialDefault,
        permission: PermissionMode::Workspace,
        native_model: None,
        model: Some(ModelSelection {
            provider_id: id.clone(),
            model_id: "fixture".into(),
        }),
    };
    store
        .apply(Mutation {
            expected_revision: 2,
            command: Command::AssignToolModels {
                assignment: ToolModels {
                    runtime_id: "openCode".into(),
                    provider_ids: vec![id.clone()],
                },
            },
        })
        .unwrap();
    store
        .apply(Mutation {
            expected_revision: 3,
            command: Command::SaveSession {
                session: Session {
                    id: uuid::Uuid::new_v4().to_string(),
                    title: "已保存".into(),
                    members: vec![member.clone()],
                    archived: false,
                    project_id: String::new(),
                },
            },
        })
        .unwrap();
    assert_eq!(
        providers::remove(&mut store, 3, &id).unwrap_err().code,
        "conflict"
    );
    let mut state = store.snapshot().unwrap();
    let groups = state.provider_references(&id);
    assert!(matches!(groups[0].kind, ProviderReferenceKind::Session));
    assert_eq!(groups[0].names, ["已保存"]);
    assert!(state.provider_references("other").is_empty());
    state.sessions = (0..6)
        .map(|number| Session {
            id: number.to_string(),
            title: format!("核对 {number} token=fixture12345"),
            project_id: String::new(),
            members: vec![member.clone()],
            archived: number % 2 == 0,
        })
        .collect();
    let groups = state.provider_references(&id);
    assert!(matches!(groups[0].kind, ProviderReferenceKind::Session));
    assert_eq!(groups[0].total, 6);
    assert_eq!(groups[0].names.len(), 4);
    assert_eq!(groups[0].names[0], "核对 5 〔已隐藏〕");
    assert_eq!(groups.len(), 1);
    assert_eq!(
        providers::add_models(&mut store, 2, &id, vec![])
            .unwrap_err()
            .code,
        "conflict"
    );
    let mut turn = ChatStart {
        retry_of: None,
        request_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: 4,
        session: Session {
            id: uuid::Uuid::new_v4().to_string(),
            title: "保留原有历史".into(),
            project_id: String::new(),
            members: vec![member.clone()],
            archived: false,
        },
        text: "原始提问".into(),
        image_ids: Vec::new(),
    };
    let started = store.begin_chat(turn.clone(), "cli".into()).unwrap();
    let removed = providers::remove(&mut store, started.snapshot.revision, &id).unwrap();
    assert!(removed.providers.is_empty());
    assert!(removed.tool_models[0].provider_ids.is_empty());
    assert_eq!(removed.sessions[1], turn.session);
    assert_eq!(removed.sessions[0].members[0], member);
    store.append_chat(&started.run.id, "原始回复").unwrap();
    let run = store
        .finish_chat(&started.run.id, ChatStatus::Completed, "")
        .unwrap();
    assert_eq!(run.member.model, member.model);
    let mut session = removed.sessions[0].clone();
    let mut revision = store.snapshot().unwrap().revision;
    turn.request_id = uuid::Uuid::new_v4().to_string();
    turn.expected_revision = revision;
    let error = store.begin_chat(turn.clone(), "cli".into()).unwrap_err();
    assert_eq!(error.code, "model_missing");
    assert!(error.message.contains("重新选择模型"));
    let page = store.chat_page(&turn.session.id, None).unwrap();
    assert_eq!(page.entries.len(), 2);
    assert_eq!(page.entries[1].text, "原始回复");

    // 保留原有失效选择只用于编辑，不允许给另一位成员新指定该服务。
    let mut invalid = session.clone();
    invalid.members[0].id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        store
            .apply(Mutation {
                expected_revision: revision,
                command: Command::SaveSession { session: invalid },
            })
            .unwrap_err()
            .code,
        "model_missing"
    );
    {
        session.members[0].model = None;
        session.members[0].native_model = Some(NativeModelSelection {
            runtime_id: member.runtime.0.clone(),
            profile_id: "openCode:local".into(),
            model_id: "replacement".into(),
        });
        let saved = store
            .apply(Mutation {
                expected_revision: revision,
                command: Command::SaveSession {
                    session: session.clone(),
                },
            })
            .unwrap();
        assert_eq!(saved.sessions[0], session);
        revision = saved.revision;
    }
    turn.expected_revision = revision;
    turn.session.members[0] = session.members[0].clone();
    store.begin_chat(turn, "cli".into()).unwrap();
    assert_eq!(store.chat_run(&run.id).unwrap().unwrap().member, member);
}

#[test]
fn discovery_never_commits_a_draft_or_reuses_a_key_at_another_destination() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("preview.db")).unwrap();
    let mut snapshot = store.snapshot().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let mut draft = input(id.clone());
    draft.name.clear();
    draft.no_auth = false;
    draft.api_key = Some("draft-value".into());
    let (provider, secret) = providers::prepare_discovery(&snapshot, draft).unwrap();
    assert_eq!(secret.as_str(), "draft-value");
    assert!(store.snapshot().unwrap().providers.is_empty());
    assert_eq!(store.snapshot().unwrap().revision, 0);
    #[cfg(windows)]
    if let CredentialRef::Vault { id } = &provider.credential {
        assert!(hanaloom_integrations::vault::get(id).is_err());
    }
    snapshot.providers.push(provider);
    for change in ["address", "protocol", "auth"] {
        let mut other = input(id.clone());
        other.no_auth = false;
        match change {
            "address" => other.base_url = "https://other.invalid/v1".into(),
            "protocol" => other.protocol = ApiProtocol::Anthropic,
            _ => other.auth_kind = AuthKind::Bearer,
        }
        assert_eq!(
            providers::prepare_discovery(&snapshot, other)
                .unwrap_err()
                .code,
            "credential_reentry"
        );
    }
    let mut anonymous = input(id);
    anonymous.api_key = Some("unused".into());
    let (_, secret) = providers::prepare_discovery(&snapshot, anonymous).unwrap();
    assert!(secret.is_empty());
}

#[test]
fn model_selection_is_atomic_and_keeps_previously_added_models() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("models.db")).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let model = |id: &str, source: &str| ModelEntry {
        id: id.into(),
        name: id.into(),
        source: source.into(),
        capabilities: Default::default(),
    };
    let mut draft = input(id.clone());
    draft.runtime_ids = Some(vec!["codex".into()]);
    draft.models = vec![model("custom", "manual"), model("custom", "manual")];
    let saved = providers::save(&mut store, 0, draft).unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.providers[0].models.len(), 1);
    assert!(model_available(
        &saved,
        "codex",
        &saved.providers[0],
        "custom"
    ));
    let mut edit = input(id.clone());
    let mut updated = model("custom", "discovered");
    updated.capabilities.context_window = Some(65536);
    edit.models = vec![updated, model("another", "discovered")];
    let saved = providers::save(&mut store, 1, edit).unwrap();
    let list = &saved.providers[0].models;
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].source, "manual");
    assert_eq!(list[1].capabilities.context_window, Some(65536));
    let mut invalid = input(id.clone());
    invalid.models = vec![model("", "manual")];
    invalid.runtime_ids = Some(vec![]);
    assert_eq!(
        providers::save(&mut store, 2, invalid).unwrap_err().code,
        "invalid_model"
    );
    assert_eq!(
        providers::save(&mut store, 1, input(id)).unwrap_err().code,
        "conflict"
    );
    let current = store.snapshot().unwrap();
    assert_eq!(current.revision, 2);
    assert_eq!(current.providers, saved.providers);
    assert_eq!(current.tool_models, saved.tool_models);
}

#[test]
fn saves_connection_and_agent_targets_atomically_and_preserves_legacy_edits() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state.db")).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let mut value = input(id.clone());
    value.runtime_ids = Some(vec![
        "codex".into(),
        "deepSeekHarness".into(),
        "codex".into(),
    ]);
    let state = providers::save(&mut store, 0, value).unwrap();
    assert_eq!(state.revision, 1);
    assert_eq!(state.tool_models.len(), 2);
    assert!(
        state
            .tool_models
            .iter()
            .all(|b| b.provider_ids == [id.clone()])
    );
    let mut invalid = input(id.clone());
    invalid.name = "不应该保存".into();
    invalid.runtime_ids = Some(vec![String::new()]);
    assert_eq!(
        providers::save(&mut store, 1, invalid).unwrap_err().code,
        "invalid_assignment"
    );
    assert_eq!(
        serde_json::to_value(store.snapshot().unwrap()).unwrap(),
        serde_json::to_value(&state).unwrap()
    );
    let state = providers::save(&mut store, 1, input(id.clone())).unwrap();
    assert!(
        state
            .tool_models
            .iter()
            .all(|b| b.provider_ids == [id.clone()])
    );
    let state = store
        .apply(Mutation {
            expected_revision: 2,
            command: Command::AssignProviderTools {
                provider_id: id.clone(),
                runtime_ids: vec!["deepSeekHarness".into()],
            },
        })
        .unwrap();
    assert!(!provider_available(&state, "codex", &state.providers[0]));
    assert!(provider_available(
        &state,
        "deepSeekHarness",
        &state.providers[0]
    ));
    let mut clear = input(id);
    clear.runtime_ids = Some(vec![]);
    let state = providers::save(&mut store, 3, clear).unwrap();
    assert!(state.tool_models.iter().all(|b| b.provider_ids.is_empty()));
}

#[test]
fn native_connection_does_not_grant_its_entire_api_catalog_to_the_owner() {
    let mut state = Snapshot::default();
    let provider = Provider {
        id: uuid::Uuid::new_v4().to_string(),
        name: "本机 Codex".into(),
        base_url: "https://fixture.invalid/v1".into(),
        protocol: ApiProtocol::OpenAiResponses,
        auth_kind: AuthKind::Bearer,
        credential: CredentialRef::Native {
            id: "codex:fixture".into(),
        },
        source: "native".into(),
        tool_catalog_loaded: true,
        models: vec![
            ModelEntry {
                id: "native-model".into(),
                name: "原模型".into(),
                source: "native".into(),
                capabilities: Default::default(),
            },
            ModelEntry {
                id: "api-only".into(),
                name: "接口型号".into(),
                source: "api".into(),
                capabilities: Default::default(),
            },
        ],
    };
    assert!(model_available(&state, "codex", &provider, "native-model"));
    assert!(!model_available(&state, "codex", &provider, "api-only"));
    assert!(!model_available(
        &state,
        "deepSeekHarness",
        &provider,
        "native-model"
    ));
    state.tool_models.push(ToolModels {
        runtime_id: "deepSeekHarness".into(),
        provider_ids: vec![provider.id.clone()],
    });
    assert!(!model_available(
        &state,
        "deepSeekHarness",
        &provider,
        "api-only"
    ));
    assert!(!model_available(
        &state,
        "deepSeekHarness",
        &provider,
        "native-model"
    ));
    assert!(!provider_available(&state, "deepSeekHarness", &provider));
    assert!(!model_available(&state, "codex", &provider, "api-only"));

    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("native.db")).unwrap();
    let saved = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SaveProvider {
                provider: provider.clone(),
                runtime_ids: None,
            },
        })
        .unwrap();
    for runtime in ["codex", "deepSeekHarness"] {
        for command in [
            Command::AssignProviderTools {
                provider_id: provider.id.clone(),
                runtime_ids: vec![runtime.into()],
            },
            Command::AssignToolModels {
                assignment: ToolModels {
                    runtime_id: runtime.into(),
                    provider_ids: vec![provider.id.clone()],
                },
            },
            Command::SaveProvider {
                provider: provider.clone(),
                runtime_ids: Some(vec![runtime.into()]),
            },
        ] {
            assert_eq!(
                store
                    .apply(Mutation {
                        expected_revision: saved.revision,
                        command
                    })
                    .unwrap_err()
                    .code,
                "invalid_assignment"
            );
        }
    }
    assert_eq!(store.snapshot().unwrap().revision, saved.revision);
    assert!(store.snapshot().unwrap().tool_models.is_empty());
}

#[test]
fn tool_assignment_and_model_overrides_persist_without_cross_tool_access() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("app.db");
    let mut store = Store::open(&path).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    providers::save(&mut store, 0, input(id.clone())).unwrap();
    let state = providers::add_models(
        &mut store,
        1,
        &id,
        vec![ModelEntry {
            id: "custom".into(),
            name: "自定义".into(),
            source: "manual".into(),
            capabilities: Default::default(),
        }],
    )
    .unwrap();
    assert!(!provider_available(&state, "codex", &state.providers[0]));
    let state = store
        .apply(Mutation {
            expected_revision: 2,
            command: Command::AssignToolModels {
                assignment: ToolModels {
                    runtime_id: "codex".into(),
                    provider_ids: vec![id.clone()],
                },
            },
        })
        .unwrap();
    assert!(provider_available(&state, "codex", &state.providers[0]));
    assert!(!provider_available(
        &state,
        "deepSeekHarness",
        &state.providers[0]
    ));
    let settings = ModelSettings {
        preset_id: None,
        match_prefix_aliases: None,
        provider_id: id.clone(),
        model_id: "custom".into(),
        context_window: Some(65536),
        image_input: Some(false),
    };
    store
        .apply(Mutation {
            expected_revision: 3,
            command: Command::ConfigureModel {
                settings: settings.clone(),
            },
        })
        .unwrap();
    let mut invalid = settings.clone();
    invalid.context_window = Some(0);
    assert!(
        store
            .apply(Mutation {
                expected_revision: 4,
                command: Command::ConfigureModel { settings: invalid }
            })
            .is_err()
    );
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.snapshot().unwrap().model_settings, [settings]);
    let state = providers::remove(&mut store, 4, &id).unwrap();
    assert!(state.model_settings.is_empty() && state.tool_models[0].provider_ids.is_empty());
}

#[test]
#[cfg(windows)]
fn vault_roundtrip_keeps_secrets_out_of_database_and_cleans_removed_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("app.db");
    let mut store = Store::open(&db).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let secret = format!("synthetic-test-{}", uuid::Uuid::new_v4());
    let mut value = input(id.clone());
    value.api_key = Some(secret.clone());
    value.no_auth = false;
    let state = providers::save(&mut store, 0, value).unwrap();
    let provider = &state.providers[0];
    let CredentialRef::Vault { id: credential_id } = &provider.credential else {
        panic!("缺少凭据引用")
    };
    let resolved = providers::resolve(provider);
    let serialized = serde_json::to_string(&state).unwrap();
    let mut changed = input(id.clone());
    changed.no_auth = false;
    changed.base_url = "https://other.invalid/v1".into();
    let rejected = providers::save(&mut store, 1, changed);
    providers::remove(&mut store, 1, &id).unwrap();
    drop(store);
    assert_eq!(&*resolved.unwrap(), &secret);
    assert!(!serialized.contains(&secret));
    assert!(
        !std::fs::read(&db)
            .unwrap()
            .windows(secret.len())
            .any(|w| w == secret.as_bytes())
    );
    assert_eq!(rejected.unwrap_err().code, "credential_reentry");
    assert!(hanaloom_integrations::vault::get(credential_id).is_err());
}
