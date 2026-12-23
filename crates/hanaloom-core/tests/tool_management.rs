use hanaloom_core::*;

#[test]
fn local_protocol_compatibility_is_independent_of_the_install_target() {
    for (runtime, accepted, rejected) in [
        (
            "codex",
            ["0.174.0", "0.177.4", "0.178.1+local"],
            ["0.144.5", "1.0.0"],
        ),
        (
            "deepSeekHarness",
            ["0.2.2-rc.5", "0.3.0-rc.2", "0.3.0-rc.10"],
            ["0.2.2-rc.4", "1.0.0"],
        ),
    ] {
        let target = adapter_install_version(runtime).unwrap();
        assert!(adapter_accepts_version(runtime, target));
        for version in accepted {
            assert_ne!(target, version);
            assert!(adapter_accepts_version(runtime, version));
        }
        for version in rejected.into_iter().chain(["unknown"]) {
            assert!(!adapter_accepts_version(runtime, version));
        }
    }
}

#[test]
fn repairing_node_keeps_a_system_cli_out_of_managed_installations() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cli.js");
    std::fs::write(&file, "").unwrap();
    let path = dir.path().join("test.db");
    let mut store = Store::open(&path).unwrap();
    let op = ToolOperation::queued(
        uuid::Uuid::new_v4().to_string(),
        "pi".into(),
        ToolOperationKind::Install,
    );
    store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::RecordToolOperation {
                operation: op.clone(),
            },
        })
        .unwrap();
    let tool = ToolInstallation {
        runtime_id: "pi".into(),
        version: "1.0.0".into(),
        root: dir.path().to_string_lossy().into(),
        entry: file.to_string_lossy().into(),
        node_based: true,
    };
    let state = store
        .finish_tool_operation(&op.id, ToolOutcome::System(tool.clone()))
        .unwrap();
    assert!(state.installations.is_empty());
    assert_eq!(state.tool_operations[0].phase, "completed");
    assert_eq!(state.runnable_tool("pi"), Some(&tool));
    drop(store);
    let mut store = Store::open(&path).unwrap();
    let (reopened, changed) = store.observe_local_tools(vec![tool]).unwrap();
    assert!(!changed);
    assert_eq!(reopened, state);
}

#[test]
fn retired_tools_are_not_offered_or_assignable_but_saved_settings_survive() {
    let mut snapshot = Snapshot::default();
    for runtime in ["codex", "retired-tool"] {
        snapshot.tool_models.push(ToolModels {
            runtime_id: runtime.into(),
            provider_ids: Vec::new(),
        });
    }
    let live: Vec<_> = snapshot.active_tool_models().collect();
    assert_eq!(live, [&snapshot.tool_models[0]]);
    assert_eq!(snapshot.tool_models.len(), 2);
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("settings.db")).unwrap();
    let err = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::AssignToolModels {
                assignment: snapshot.tool_models.pop().unwrap(),
            },
        })
        .unwrap_err();
    assert_eq!(err.code, "invalid_assignment");
    assert_eq!(store.snapshot().unwrap().revision, 0);
}

#[test]
fn updates_survive_restart_and_uninstall_keeps_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let entry = dir.path().join("entry.js");
    std::fs::write(&entry, "fixture").unwrap();
    let mut store = Store::open(&path).unwrap();
    let install = ToolOperation {
        id: uuid::Uuid::new_v4().to_string(),
        runtime_id: "codex".into(),
        kind: Some(ToolOperationKind::Install),
        phase: "verifying".into(),
        message: "验证中".into(),
        error_code: None,
        finished: false,
    };
    let pending = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::RecordToolOperation {
                operation: install.clone(),
            },
        })
        .unwrap();
    let installation = ToolInstallation {
        runtime_id: "codex".into(),
        version: "1.0.0".into(),
        root: dir.path().to_string_lossy().into(),
        entry: entry.to_string_lossy().into(),
        node_based: true,
    };
    let mut foreign_installation = installation.clone();
    foreign_installation.runtime_id = "pi".into();
    assert_eq!(
        store
            .finish_tool_operation(&install.id, ToolOutcome::Managed(foreign_installation))
            .unwrap_err()
            .code,
        "invalid_operation"
    );
    assert_eq!(store.snapshot().unwrap(), pending);
    let mut state = store
        .finish_tool_operation(&install.id, ToolOutcome::Managed(installation))
        .unwrap();
    assert_eq!(state.revision, pending.revision + 1);
    assert_eq!(state.tool_operations[0].phase, "completed");
    assert_eq!(state.installations[0].version, "1.0.0");
    state = store
        .apply(Mutation {
            expected_revision: state.revision,
            command: Command::SaveProvider {
                provider: Provider {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: "保留的服务".into(),
                    base_url: "http://127.0.0.1:12345/v1".into(),
                    protocol: ApiProtocol::OpenAiResponses,
                    auth_kind: AuthKind::ApiKey,
                    credential: CredentialRef::None,
                    models: vec![ModelEntry {
                        id: "fixture".into(),
                        name: "fixture".into(),
                        source: "manual".into(),
                        capabilities: Default::default(),
                    }],
                    source: "manual".into(),
                    tool_catalog_loaded: false,
                },
                runtime_ids: Some(vec!["codex".into()]),
            },
        })
        .unwrap();
    state = store
        .apply(Mutation {
            expected_revision: state.revision,
            command: Command::RecordToolUpdates {
                updates: vec![ToolUpdate {
                    runtime_id: "codex".into(),
                    installed_version: Some("1.0.0".into()),
                    latest_version: Some("1.1.0".into()),
                    checked_at: 100,
                    status: ToolUpdateStatus::Available,
                    message: "fixture".into(),
                }],
            },
        })
        .unwrap();
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.snapshot().unwrap(), state);
    let uninstall = ToolOperation {
        id: uuid::Uuid::new_v4().to_string(),
        kind: Some(ToolOperationKind::Uninstall),
        phase: "uninstalling".into(),
        message: "卸载中".into(),
        ..install
    };
    let pending = store
        .apply(Mutation {
            expected_revision: state.revision,
            command: Command::RecordToolOperation {
                operation: uninstall.clone(),
            },
        })
        .unwrap();
    let removed = store
        .finish_tool_operation(&uninstall.id, ToolOutcome::Removed)
        .unwrap();
    assert_eq!(removed.revision, pending.revision + 1);
    assert!(removed.tool_operations[1].finished);
    assert!(removed.installations.is_empty() && removed.tool_updates.is_empty());
    assert_eq!(removed.disabled_runtimes, ["codex"]);
    assert_eq!(removed.providers, state.providers);
    assert_eq!(removed.tool_models, state.tool_models);
    assert_eq!(removed.sessions, state.sessions);
    let mut legacy = serde_json::to_value(Snapshot::default()).unwrap();
    legacy.as_object_mut().unwrap().remove("disabledRuntimes");
    legacy.as_object_mut().unwrap().remove("toolUpdates");
    assert_eq!(
        serde_json::from_value::<Snapshot>(legacy).unwrap(),
        Snapshot::default()
    );
}
