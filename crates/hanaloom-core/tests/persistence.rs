use hanaloom_core::*;
use rusqlite::Connection;

#[test]
fn language_and_theme_are_independent_persisted_preferences() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("appearance.db");
    let mut store = Store::open(&db).unwrap();
    let initial = store.snapshot().unwrap();
    let mut legacy = serde_json::to_value(&initial).unwrap();
    legacy.as_object_mut().unwrap().remove("language");
    assert_eq!(
        serde_json::from_value::<Snapshot>(legacy).unwrap().language,
        Language::System
    );
    let system = store
        .apply(Mutation {
            expected_revision: initial.revision,
            command: Command::SetTheme {
                theme: Theme::System,
            },
        })
        .unwrap();
    let mut revision = system.revision;
    for (tag, language) in [
        ("zh-CN", Language::Chinese),
        ("system", Language::System),
        ("en", Language::English),
    ] {
        let command =
            serde_json::from_value(serde_json::json!({"type":"setLanguage","language":tag}))
                .unwrap();
        let result = store
            .apply(Mutation {
                expected_revision: revision,
                command,
            })
            .unwrap();
        assert_eq!(result.language, language);
        assert_eq!(result.theme, Theme::System);
        assert_eq!(result.sessions, initial.sessions);
        revision = result.revision;
    }
    assert!(
        serde_json::from_value::<Command>(
            serde_json::json!({"type":"setLanguage","language":"fr"})
        )
        .is_err()
    );
    drop(store);
    let saved = Store::open(&db).unwrap().snapshot().unwrap();
    assert_eq!(saved.language, Language::English);
    assert_eq!(saved.theme, Theme::System);
}

#[test]
fn version_one_upgrade_backs_up_once_and_preserves_the_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    let expected = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SetMaxConcurrentRuns { limit: 23 },
        })
        .unwrap();
    drop(store);
    let old = Connection::open(&db).unwrap();
    old.execute_batch(
        "DROP TRIGGER team_receipt_removed; DROP TABLE team_receipts; PRAGMA user_version=1;",
    )
    .unwrap();
    drop(old);
    for _ in 0..2 {
        let upgraded = Store::open(&db).unwrap();
        assert_eq!(upgraded.snapshot().unwrap(), expected);
        assert!(
            upgraded
                .agent_flow("empty", None, None)
                .unwrap()
                .signals
                .is_empty()
        );
    }
    let copies = std::fs::read_dir(temp.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "bak"))
        .collect::<Vec<_>>();
    assert_eq!(copies.len(), 1);
    let backup = Connection::open(&copies[0]).unwrap();
    assert_eq!(
        backup
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        1
    );
    drop(backup);
    assert_eq!(
        Store::read_committed(&copies[0], |s| s.snapshot()).unwrap(),
        expected
    );
}

#[test]
fn missing_lookup_indexes_are_installed_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("indexes.db");
    drop(Store::open(&path).unwrap());
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "DROP INDEX team_results; DROP INDEX team_wakes; DROP INDEX session_runs;
         CREATE TABLE session_runs(id INTEGER);",
    )
    .unwrap();
    assert!(Store::open(&path).is_err());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('team_results','team_wakes')",
            [],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        0
    );
    db.execute_batch("DROP TABLE session_runs").unwrap();
    drop(Store::open(&path).unwrap());
}

#[test]
fn studio_upgrade_creates_one_verified_backup_and_keeps_existing_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("existing.db");
    let state = Store::open(&path).unwrap().snapshot().unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "DROP TABLE studio_versions; DROP TABLE studio_tracking; DROP TABLE studio_blobs;
        DROP TABLE studio_decisions; DROP TABLE studio_nodes; PRAGMA user_version=2;",
    )
    .unwrap();
    drop(db);
    for _ in 0..2 {
        assert_eq!(Store::open(&path).unwrap().snapshot().unwrap(), state);
    }
    let files = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|s| s == "bak"))
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 1);
    let backup =
        Connection::open_with_flags(&files[0], rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        backup
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        backup
            .query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    let upgraded = Connection::open(&path).unwrap();
    assert_eq!(
        upgraded
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        3
    );
    assert_eq!(
        upgraded
            .query_row("SELECT COUNT(*) FROM studio_versions", [], |r| r
                .get::<_, u32>(0))
            .unwrap(),
        0
    );
}

#[test]
fn legacy_v2_indexes_preserve_private_text_and_ignore_non_assignment_posts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let expected = Store::open(&path).unwrap().snapshot().unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        r#"DROP INDEX team_results; DROP INDEX team_wakes;
           DROP INDEX team_assignments; DROP INDEX session_runs;
           DROP INDEX team_plans; DROP INDEX team_feedback; DROP INDEX team_mentions;
           INSERT INTO agent_messages(root_run,sender,recipient,body) VALUES
             ('r','s','@team','{"roles":{"a":"初始分工"}}'),
             ('r','s','@team','{"text":"旧消息"}'),
             ('r','s','@team','{"roles":{}}'),
             ('r','s','@team','无效旧记录'),
             ('r','s','@team','{"roles":{"a":"最新分工"}}'),
             ('r','s','another','私信并非 JSON'),
             ('r','s','another','{"roles":{"a":"私信"}}');"#,
    )
    .unwrap();
    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        assert_eq!(store.snapshot().unwrap(), expected);
        assert_eq!(
            store.team_roles("r").unwrap(),
            [("a".into(), "最新分工".into())].into()
        );
    }
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        3
    );
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM agent_messages", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        7
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='index' AND name IN
        ('team_results','team_wakes','team_assignments','team_plans','team_feedback','team_mentions','session_runs')",
            [],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        7
    );
}

#[test]
fn active_run_limit_defaults_to_100_and_persists_only_in_range() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.snapshot().unwrap().max_concurrent_runs.get(), 100);
    for limit in [1, 73, 400] {
        let revision = store.snapshot().unwrap().revision;
        store
            .apply(Mutation {
                expected_revision: revision,
                command: Command::SetMaxConcurrentRuns { limit },
            })
            .unwrap();
        assert_eq!(
            Store::open(&db)
                .unwrap()
                .snapshot()
                .unwrap()
                .max_concurrent_runs
                .get(),
            limit
        );
    }
    let revision = store.snapshot().unwrap().revision;
    for limit in [0, 401] {
        assert_eq!(
            store
                .apply(Mutation {
                    expected_revision: revision,
                    command: Command::SetMaxConcurrentRuns { limit }
                })
                .unwrap_err()
                .code,
            "invalid_concurrency"
        );
    }
    let state = store.snapshot().unwrap();
    assert_eq!(
        (state.revision, state.max_concurrent_runs.get()),
        (revision, 400)
    );
}

#[test]
fn persists_chinese_project_and_session_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("中文 项目");
    std::fs::create_dir(&project).unwrap();
    let db = temp.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    let state = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::AddProject {
                path: project.to_str().unwrap().into(),
            },
        })
        .unwrap();
    let session = Session {
        archived: false,
        id: uuid::Uuid::new_v4().to_string(),
        project_id: state.projects[0].id.clone(),
        title: "实现一个可验证的工具".into(),
        members: vec![Member {
            mcp_ids: None,
            bindings: Vec::new(),
            id: uuid::Uuid::new_v4().to_string(),
            name: "研究员".into(),
            runtime: RuntimeKind("codex".into()),
            prompt: "请核对来源并保留不同意见。".into(),
            reasoning: ReasoningEffort::OfficialDefault,
            permission: PermissionMode::Workspace,
            model: None,
            native_model: None,
        }],
    };
    let state = store
        .apply(Mutation {
            expected_revision: 1,
            command: Command::SaveSession { session },
        })
        .unwrap();
    drop(store);
    assert_eq!(Store::open(&db).unwrap().snapshot().unwrap(), state);
    let conn = Connection::open(&db).unwrap();
    let count: u32 = conn
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, state.revision);
}

#[test]
fn rejects_stale_writes_and_invalid_input_without_partial_events() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.db");
    let mut first = Store::open(&db).unwrap();
    let mut second = Store::open(&db).unwrap();
    first
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SetTheme { theme: Theme::Dark },
        })
        .unwrap();
    let error = second
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SetTheme {
                theme: Theme::Light,
            },
        })
        .unwrap_err();
    assert_eq!(error.code, "conflict");
    let error = second
        .apply(Mutation {
            expected_revision: 1,
            command: Command::AddProject {
                path: "relative/project".into(),
            },
        })
        .unwrap_err();
    assert_eq!(error.code, "invalid_path");
    assert_eq!(first.snapshot().unwrap().theme, Theme::Dark);
    let conn = Connection::open(&db).unwrap();
    let count: u32 = conn
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn duplicate_project_does_not_create_another_revision() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::open(&temp.path().join("state.db")).unwrap();
    let command = Command::AddProject {
        path: temp.path().to_str().unwrap().into(),
    };
    let first = store
        .apply(Mutation {
            expected_revision: 0,
            command: command.clone(),
        })
        .unwrap();
    let second = store
        .apply(Mutation {
            expected_revision: 1,
            command,
        })
        .unwrap();
    assert_eq!(first, second);
}

#[test]
fn newer_schema_is_not_modified() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.db");
    let conn = Connection::open(&db).unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    assert!(matches!(Store::open(&db), Err(e) if e.code == "newer_database"));
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 99);
}

#[test]
fn unknown_database_is_left_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE sample(id INTEGER); INSERT INTO sample VALUES (42);")
        .unwrap();
    for version in [0, 1] {
        conn.pragma_update(None, "user_version", version).unwrap();
        assert!(matches!(Store::open(&db),Err(e) if e.code=="unknown_database"));
        assert_eq!(
            conn.query_row("SELECT id FROM sample", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            42
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='table'",
                [],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
            1
        );
    }
}

#[test]
fn session_and_navigation_share_persistent_commands() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    let state = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::AddProject {
                path: temp.path().to_str().unwrap().into(),
            },
        })
        .unwrap();
    let project_id = state.active_project_id.unwrap();
    let session = Session {
        id: uuid::Uuid::new_v4().to_string(),
        title: "架构核查".into(),
        project_id,
        archived: false,
        members: vec![Member {
            mcp_ids: None,
            bindings: Vec::new(),
            id: uuid::Uuid::new_v4().to_string(),
            name: "研究员".into(),
            runtime: RuntimeKind("codex".into()),
            prompt: "核查来源".into(),
            reasoning: ReasoningEffort::OfficialDefault,
            permission: PermissionMode::Workspace,
            model: None,
            native_model: None,
        }],
    };
    store
        .apply(Mutation {
            expected_revision: 1,
            command: Command::SaveSession {
                session: session.clone(),
            },
        })
        .unwrap();
    let state = store
        .apply(Mutation {
            expected_revision: 2,
            command: Command::OpenSession {
                session_id: session.id.clone(),
                origin: None,
            },
        })
        .unwrap();
    assert_eq!(state.view, View::Chat);
    assert_eq!(state.active_session_id, Some(session.id.clone()));
    assert_eq!(state.sessions[0].members[0].prompt, "核查来源");
    let state = store
        .apply(Mutation {
            expected_revision: 3,
            command: Command::SetSessionArchived {
                session_id: session.id,
                archived: true,
            },
        })
        .unwrap();
    drop(store);
    assert_eq!(Store::open(&db).unwrap().snapshot().unwrap(), state);
}

#[test]
fn session_with_no_agent_does_not_create_state_or_events() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::open(&temp.path().join("state.db")).unwrap();
    let error = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SaveSession {
                session: Session {
                    id: uuid::Uuid::new_v4().to_string(),
                    title: "空会话".into(),
                    archived: false,
                    project_id: String::new(),
                    members: vec![],
                },
            },
        })
        .unwrap_err();
    assert_eq!(error.code, "invalid_members");
    assert_eq!(store.snapshot().unwrap(), Snapshot::default());
}
