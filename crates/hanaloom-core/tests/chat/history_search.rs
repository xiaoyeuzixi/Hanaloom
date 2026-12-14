use super::*;

fn change(store: &mut Store, command: Command) -> Snapshot {
    store
        .apply(Mutation {
            expected_revision: store.snapshot().unwrap().revision,
            command,
        })
        .unwrap()
}

#[test]
fn history_navigation_checks_the_open_view_when_workers_advance_the_revision() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("navigation.db")).unwrap();
    let turn = input();
    let sid = turn.session.id.clone();
    store.begin_chat(turn, "test".into()).unwrap();
    let at = change(
        &mut store,
        Command::Navigate {
            view: View::Sessions,
        },
    );
    let open = Command::OpenSession {
        session_id: sid.clone(),
        origin: Some(NavigationOrigin {
            view: at.view,
            session_id: at.active_session_id,
            draft_id: at.chat_draft.map(|d| d.id),
        }),
    };
    change(&mut store, Command::SetTheme { theme: Theme::Dark });
    let mutation = Mutation {
        expected_revision: at.revision,
        command: open,
    };
    assert_eq!(
        store.apply(mutation.clone()).unwrap().active_session_id,
        Some(sid)
    );
    assert_eq!(store.apply(mutation).unwrap_err().code, "conflict");
}

#[test]
fn history_search_preserves_literal_text_cursor_and_current_mcp_scope() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("history.db")).unwrap();
    let mut turn = input();
    turn.text = "中文检索 %_ 单独匹配".into();
    let sid = turn.session.id.clone();
    store.begin_chat(turn.clone(), "test".into()).unwrap();
    for n in 0..53 {
        store
            .append_chat(
                &turn.request_id,
                &format!("{}中文检索 %_ TAG{n}", "前".repeat(40)),
            )
            .unwrap();
    }
    store
        .finish_chat(&turn.request_id, ChatStatus::Completed, "")
        .unwrap();
    let mut query = HistoryQuery {
        query: "中文检索 %_".into(),
        cursor: None,
    };
    let mut positions = Vec::new();
    loop {
        let result = store.search_history(&query, false, None).unwrap();
        for hit in result.hits {
            assert_eq!(hit.session_id, sid);
            assert_eq!(hit.matched, query.query);
            if hit.speaker == "助手" {
                assert!(hit.leading.starts_with('…'));
            }
            positions.push(hit.sequence);
        }
        query.cursor = result.next_cursor;
        if query.cursor.is_none() {
            break;
        }
    }
    assert_eq!(positions, (1..=54).rev().collect::<Vec<_>>());
    let literal = |q: &str| {
        store
            .search_history(
                &HistoryQuery {
                    query: q.into(),
                    cursor: None,
                },
                false,
                None,
            )
            .unwrap()
    };
    assert!(literal("中文检索 %__X").hits.is_empty());
    assert!(literal("中文检索%TAG").hits.is_empty());
    assert_eq!(literal("taG49").hits[0].matched, "TAG49");
    assert_eq!(store.history_before(&sid, 1).unwrap(), Some(26));
    assert_eq!(store.history_before(&sid, 54).unwrap(), None);
    assert!(store.history_before("another-session", 1).is_err());
    assert!(
        store
            .search_history(&query, false, Some(&[]))
            .unwrap()
            .hits
            .is_empty()
    );
    let selected = [sid.clone()];
    let local = Some(&selected[..]);
    assert_eq!(
        store
            .external_history(&query, false, None)
            .unwrap_err()
            .code,
        "mcp_access"
    );
    store
        .set_external_mcp_access(ExternalMcpAccess::ReadOnly)
        .unwrap();
    for client in [local, None] {
        assert_eq!(
            store
                .external_history(&query, false, client)
                .unwrap()
                .hits
                .len(),
            40
        );
    }
    let archive = |archived| Command::SetSessionArchived {
        session_id: sid.clone(),
        archived,
    };
    change(&mut store, archive(true));
    assert!(
        store
            .search_history(&query, false, None)
            .unwrap()
            .hits
            .is_empty()
    );
    assert_eq!(
        store.search_history(&query, true, None).unwrap().hits.len(),
        40
    );
    assert!(
        store
            .external_history(&query, false, None)
            .unwrap()
            .hits
            .is_empty()
    );
    assert_eq!(
        store
            .external_history(&query, true, local)
            .unwrap()
            .hits
            .len(),
        40
    );
    change(&mut store, archive(false));
    assert_eq!(
        store
            .external_history(&query, false, local)
            .unwrap()
            .hits
            .len(),
        40
    );
    let state = change(
        &mut store,
        Command::AddProject {
            path: dir.path().to_string_lossy().into_owned(),
        },
    );
    change(
        &mut store,
        Command::SetSessionProject {
            session_id: sid,
            project_id: state.projects[0].id.clone(),
        },
    );
    assert_eq!(
        store
            .search_history(&query, false, None)
            .unwrap()
            .hits
            .len(),
        40
    );
    for client in [local, None] {
        assert!(
            store
                .external_history(&query, false, client)
                .unwrap()
                .hits
                .is_empty()
        );
    }
    for bad in ["".to_string(), "x".repeat(129), "a\0b".into()] {
        query.query = bad;
        assert_eq!(
            store.search_history(&query, false, None).unwrap_err().code,
            "history_query"
        );
    }
}
