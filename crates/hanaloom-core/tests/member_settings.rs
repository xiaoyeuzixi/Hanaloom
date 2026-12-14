use hanaloom_core::*;

#[test]
fn native_model_and_reasoning_survive_restart_without_crossing_runtimes() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    let mut session = Session {
        id: uuid::Uuid::new_v4().to_string(),
        title: "自定义模型".into(),
        archived: false,
        project_id: String::new(),
        members: vec![Member {
            mcp_ids: None,
            bindings: Vec::new(),
            id: uuid::Uuid::new_v4().to_string(),
            name: "成员".into(),
            runtime: RuntimeKind("kimiCode".into()),
            prompt: String::new(),
            reasoning: ReasoningEffort::High,
            permission: PermissionMode::Workspace,
            model: None,
            native_model: Some(NativeModelSelection {
                runtime_id: "kimiCode".into(),
                profile_id: "kimiCode:custom".into(),
                model_id: "region/custom-a".into(),
            }),
        }],
    };
    let saved = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SaveSession {
                session: session.clone(),
            },
        })
        .unwrap();
    session.members[0].runtime = RuntimeKind("codex".into());
    assert_eq!(
        store
            .apply(Mutation {
                expected_revision: 1,
                command: Command::SaveSession { session }
            })
            .unwrap_err()
            .code,
        "invalid_native_model"
    );
    drop(store);
    assert_eq!(Store::open(&db).unwrap().snapshot().unwrap(), saved);
}

#[test]
fn official_effort_ranges_do_not_guess_gateway_aliases_or_protocols() {
    let kimi = reasoning_preset("kimi-k3.1-pro", &ApiProtocol::OpenAiChat).unwrap();
    assert!(!kimi.efforts.contains(&ReasoningEffort::Medium));
    assert!(kimi.efforts.contains(&ReasoningEffort::Max));
    assert!(reasoning_preset("region/kimi-k3.1-pro", &ApiProtocol::OpenAiChat).is_none());
    assert!(reasoning_preset("kimi-k3.1-pro", &ApiProtocol::Gemini).is_none());
}
