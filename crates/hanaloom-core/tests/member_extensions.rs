use hanaloom_core::*;
use serde_json::json;

fn member() -> Member {
    serde_json::from_value(json!({
        "id":uuid::Uuid::new_v4().to_string(), "name":"成员", "runtime":"codex",
        "prompt":"", "reasoning":"officialDefault", "permission":"readOnly"
    }))
    .unwrap()
}

fn saved_agent(member: Member) -> Command {
    Command::SaveSession {
        session: Session {
            id: uuid::Uuid::new_v4().to_string(),
            title: "技能会话".into(),
            archived: false,
            project_id: String::new(),
            members: vec![member],
        },
    }
}

fn entry(id: &str, kind: ExtensionKind) -> ExtensionEntry {
    ExtensionEntry {
        id: id.into(),
        kind,
        name: "核对".into(),
        description: String::new(),
        version: "1".into(),
        source_url: None,
        file_count: 0,
        enabled: true,
        tools: Vec::new(),
    }
}

#[test]
fn imported_skill_is_durable_idempotent_and_only_reaches_its_member() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let skill = entry("skill:notes", ExtensionKind::Skill);
    let body = "文".repeat(30_000);
    let mut store = Store::open(&db).unwrap();
    let saved = store.install_extension(skill.clone(), &body).unwrap();
    assert_eq!(
        store.install_extension(skill.clone(), &body).unwrap(),
        saved
    );
    assert_eq!(
        store
            .install_extension(skill.clone(), "变更")
            .unwrap_err()
            .code,
        "extension_version"
    );
    drop(store);
    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.snapshot().unwrap(), saved);
    let mut assigned = member();
    assigned.bindings.push(MemberBinding::Skill {
        id: skill.id.clone(),
    });
    assert!(
        store
            .member_skill_text(&saved, &assigned)
            .unwrap()
            .contains(&body)
    );
    assert!(
        store
            .member_skill_text(&saved, &member())
            .unwrap()
            .is_empty()
    );
    let off = store
        .change_extension(saved.revision, &skill.id, Some(false))
        .unwrap();
    assert_eq!(
        store.member_skill_text(&off, &assigned).unwrap_err().code,
        "extension_unavailable"
    );
    let removed = store
        .change_extension(off.revision, &skill.id, None)
        .unwrap();
    assert!(removed.extensions.is_empty());
    assert_eq!(
        store.extension_content(&skill.id).unwrap_err().code,
        "extension_missing"
    );
}

#[test]
fn removing_skills_commits_once_and_preserves_other_versions_and_member_history() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    let files = [ExtensionFile {
        path: "sample.txt".into(),
        bytes: vec![1, 2],
    }];
    let ids = ["skill:first", "skill:second"].map(String::from);
    for id in &ids {
        store
            .install_extension_files(entry(id, ExtensionKind::Skill), "旧内容", &files)
            .unwrap();
    }
    let mut pinned = member();
    pinned
        .bindings
        .push(MemberBinding::Skill { id: ids[0].clone() });
    let saved = store.snapshot().unwrap();
    store
        .apply(Mutation {
            expected_revision: saved.revision,
            command: saved_agent(pinned.clone()),
        })
        .unwrap();
    let other = entry("skill:other-version", ExtensionKind::Skill);
    let before = store.install_extension(other.clone(), "新内容").unwrap();
    let removed = store.remove_skills(before.revision, &ids).unwrap();
    assert_eq!(removed.revision, before.revision + 1);
    assert_eq!(removed.extensions, std::slice::from_ref(&other));
    assert_eq!(removed.sessions[0].members[0].bindings, pinned.bindings);
    assert_eq!(
        validate_bindings(&removed, &pinned).unwrap_err().code,
        "extension_unavailable"
    );
    drop(store);
    let store = Store::open(&db).unwrap();
    assert_eq!(store.snapshot().unwrap(), removed);
    assert_eq!(store.extension_content(&other.id).unwrap(), "新内容");
    for item in &saved.extensions {
        assert_eq!(
            store.extension_content(&item.id).unwrap_err().code,
            "extension_missing"
        );
        assert!(store.extension_files(item).is_err());
    }
}

#[test]
fn invalid_or_interrupted_skill_batch_leaves_all_installed_content_intact() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    let ids = ["skill:first", "skill:second"].map(String::from);
    for id in &ids {
        store
            .install_extension(entry(id, ExtensionKind::Skill), "正文")
            .unwrap();
    }
    let before = store
        .install_extension(entry("mcp:test", ExtensionKind::Mcp), "[]")
        .unwrap();
    let revision = before.revision;
    assert_eq!(
        store.remove_skills(revision - 1, &ids).unwrap_err().code,
        "conflict"
    );
    assert!(store.remove_skills(revision, &[]).is_err());
    for bad in ["skill:first", "skill:missing", "mcp:test"] {
        let selected = [ids[0].clone(), bad.into()];
        assert!(store.remove_skills(revision, &selected).is_err());
    }
    // 在第二条删除时让 SQLite 报错，验证首条删除也随事务回滚。
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_second BEFORE DELETE ON extension_contents
             WHEN OLD.id='skill:second' BEGIN SELECT RAISE(ABORT,'test'); END;",
        )
        .unwrap();
    assert!(store.remove_skills(revision, &ids).is_err());
    assert_eq!(store.snapshot().unwrap(), before);
    assert_eq!(store.extension_content("mcp:test").unwrap(), "[]");
    for id in ids {
        assert_eq!(store.extension_content(&id).unwrap(), "正文");
    }
}

#[test]
fn runtime_reads_only_current_enabled_mcp_extensions() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    assert!(store.enabled_mcp_extensions().unwrap().is_empty());
    let first = entry("mcp:first", ExtensionKind::Mcp);
    let mut second = entry("mcp:second", ExtensionKind::Mcp);
    second.name = "另一个服务".into();
    store
        .install_extension(entry("skill:notes", ExtensionKind::Skill), "技能")
        .unwrap();
    store.install_extension(first.clone(), "[]").unwrap();
    let state = store.install_extension(second.clone(), "[]").unwrap();
    assert_eq!(
        store.enabled_mcp_extensions().unwrap(),
        [first.clone(), second.clone()]
    );
    store
        .change_extension(state.revision, &first.id, Some(false))
        .unwrap();
    drop(store);
    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.enabled_mcp_extensions().unwrap(), [second.clone()]);
    let revision = store.snapshot().unwrap().revision;
    store.change_extension(revision, &second.id, None).unwrap();
    assert!(store.enabled_mcp_extensions().unwrap().is_empty());
}

#[test]
fn mcp_cannot_be_enabled_through_a_session_binding() {
    assert!(
        serde_json::from_str::<MemberBinding>(
            r#"{"kind":"mcp","id":"mcp:service","tools":["read"]}"#
        )
        .is_err()
    );
}

#[test]
fn companion_files_survive_restart_and_conflicting_paths_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let skill = entry("skill:bundle", ExtensionKind::Skill);
    let file = |path: &str| ExtensionFile {
        path: path.into(),
        bytes: vec![0, 255],
    };
    let files = [file("scripts/check.mjs"), file("assets/reference.txt")];
    let mut store = Store::open(&db).unwrap();
    for path in [
        "../out",
        "/out",
        "file:stream",
        "notes/CoM¹.txt",
        "notes/a.",
    ] {
        assert!(validate_extension_files(&[file(path)]).is_err(), "{path}");
    }
    for paths in [["asset", "ASSET"], ["assets", "ASSETS/child"]] {
        assert!(validate_extension_files(&paths.map(file)).is_err());
    }
    let installed = store
        .install_extension_files(skill.clone(), "读取资源", &files)
        .unwrap();
    assert_eq!(
        store
            .install_extension_files(skill, "读取资源", &files)
            .unwrap(),
        installed
    );
    drop(store);
    let mut store = Store::open(&db).unwrap();
    let saved = &store.snapshot().unwrap().extensions[0];
    assert_eq!(saved.file_count, 2);
    assert_eq!(
        store.extension_files(saved).unwrap(),
        [file("assets/reference.txt"), file("scripts/check.mjs")]
    );
    store
        .change_extension(installed.revision, &saved.id, None)
        .unwrap();
    assert_eq!(
        store.extension_files(saved).unwrap_err().code,
        "extension_files"
    );
}

#[test]
fn fixed_skill_source_is_recorded_without_reenabling_an_existing_version() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state.db")).unwrap();
    let mut skill = entry("skill:notes", ExtensionKind::Skill);
    let saved = store.install_extension(skill.clone(), "核对资料").unwrap();
    let disabled = store
        .change_extension(saved.revision, &skill.id, Some(false))
        .unwrap();
    skill.source_url = Some(
        "https://github.com/owner/repo/blob/0123456789012345678901234567890123456789/SKILL.md"
            .into(),
    );
    let with_source = store.install_extension(skill.clone(), "核对资料").unwrap();
    assert_eq!(with_source.revision, disabled.revision + 1);
    assert_eq!(with_source.extensions[0].source_url, skill.source_url);
    assert!(!with_source.extensions[0].enabled);
    assert_eq!(
        store.install_extension(skill, "核对资料").unwrap(),
        with_source
    );
}

#[test]
fn session_skill_update_rejects_disabled_skills_for_new_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state.db")).unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let skill = entry("skill:notes", ExtensionKind::Skill);
    let state = store.install_extension(skill.clone(), "核对资料").unwrap();
    let member = member();
    let session = Session {
        id: uuid::Uuid::new_v4().to_string(),
        title: "已有单聊".into(),
        project_id: String::new(),
        members: vec![member.clone()],
        archived: false,
    };
    store
        .apply(Mutation {
            expected_revision: state.revision,
            command: Command::SaveSession {
                session: session.clone(),
            },
        })
        .unwrap();
    let revision = store.snapshot().unwrap().revision;
    let set = |store: &mut Store, revision| {
        let mut updated = session.clone();
        updated.members[0].bindings.push(MemberBinding::Skill {
            id: skill.id.clone(),
        });
        store.apply(Mutation {
            expected_revision: revision,
            command: Command::SaveSession { session: updated },
        })
    };
    let saved = set(&mut store, revision).unwrap();
    let state = store.snapshot().unwrap();
    assert_eq!(saved.revision, state.revision);
    let mut expected = session.clone();
    expected.members[0].bindings = vec![MemberBinding::Skill {
        id: skill.id.clone(),
    }];
    assert_eq!(state.sessions, [expected]);
    let disabled = store
        .change_extension(state.revision, &skill.id, Some(false))
        .unwrap();
    assert_eq!(
        set(&mut store, state.revision).unwrap_err().code,
        "conflict"
    );
    // 已保存的历史绑定仍可编辑，但不能为新会话指定已停用技能。
    let mut new_member = member.clone();
    new_member.bindings = vec![MemberBinding::Skill {
        id: skill.id.clone(),
    }];
    assert_eq!(
        store
            .apply(Mutation {
                expected_revision: disabled.revision,
                command: saved_agent(new_member)
            })
            .unwrap_err()
            .code,
        "extension_unavailable"
    );
    assert_eq!(
        validate_bindings(&disabled, &disabled.sessions[0].members[0])
            .unwrap_err()
            .code,
        "extension_unavailable"
    );
    assert_eq!(store.snapshot().unwrap(), disabled);
}

#[test]
fn installing_another_skill_version_keeps_session_bindings_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.db");
    let mut store = Store::open(&db).unwrap();
    let version = |id: &str| ExtensionEntry {
        name: "notes".into(),
        version: "1.0.0".into(),
        ..entry(id, ExtensionKind::Skill)
    };
    let earlier = version("skill:notes:AAAA");
    let later = version("skill:notes:BBBB");
    let state = store.install_extension(earlier.clone(), "旧内容").unwrap();
    let mut pinned = member();
    pinned.bindings = vec![MemberBinding::Skill {
        id: earlier.id.clone(),
    }];
    store
        .apply(Mutation {
            expected_revision: state.revision,
            command: saved_agent(pinned.clone()),
        })
        .unwrap();
    store.install_extension(later.clone(), "新内容").unwrap();
    drop(store);
    let mut store = Store::open(&db).unwrap();
    let state = store.snapshot().unwrap();
    assert_eq!(state.sessions[0].members[0].bindings, pinned.bindings);
    let mut upgraded = member();
    upgraded.bindings = vec![MemberBinding::Skill {
        id: later.id.clone(),
    }];
    for (member, expected, absent) in [
        (&state.sessions[0].members[0], "旧内容", "新内容"),
        (&upgraded, "新内容", "旧内容"),
    ] {
        let text = store.member_skill_text(&state, member).unwrap();
        assert!(text.contains(expected) && !text.contains(absent));
    }
    let disabled = store
        .change_extension(state.revision, &later.id, Some(false))
        .unwrap();
    assert!(store.member_skill_text(&disabled, &pinned).is_ok());
    assert_eq!(
        store
            .member_skill_text(&disabled, &upgraded)
            .unwrap_err()
            .code,
        "extension_unavailable"
    );
}
