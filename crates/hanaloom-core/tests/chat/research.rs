use super::input;
use hanaloom_core::*;
use uuid::Uuid;

#[test]
fn search_evidence_obeys_scope_and_cancellation_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("research.db");
    let mut store = Store::open(&path).unwrap();
    let mut request = input();
    let mut connection = SearchConnection {
        id: Uuid::new_v4().to_string(),
        provider: SearchProvider::Mwmbl,
        endpoint: "https://example.invalid/search".into(),
        credential_id: None,
        verified_at: Some(100),
    };
    store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SetSearchConnection {
                connection: Some(connection.clone()),
            },
        })
        .unwrap();
    request.expected_revision = store.snapshot().unwrap().revision;
    let first = store.begin_chat(request.clone(), "v".into()).unwrap().run;
    let source = WebSource {
        id: "W0123456789ab-1".into(),
        title: "SQLite".into(),
        url: "https://example.org/sqlite".into(),
        snippet: "网页摘要".into(),
    };
    let evidence = SearchEvidence {
        queries: Vec::new(),
        partial: false,
        provider: connection.provider,
        fetched_at: 100,
        sources: vec![
            source.clone(),
            WebSource {
                id: "W0123456789ab-3".into(),
                title: "图例 [SQLite]\n## <示例>".into(),
                url: "https://example.org/a_(b)?q=one&x=two".into(),
                snippet: "第一行\n![图](https://example.invalid/image)".into(),
            },
        ],
    };
    store
        .record_agent_search(&first.id, &connection, "SQLite", &evidence)
        .unwrap();
    let page_snapshot = WebPage {
        final_url: source.url.clone(),
        fetched_at: 101,
        sha256: "a".repeat(64),
        truncated: false,
        paragraphs: vec!["选中的公开原文".into(), "未交付的第二段".into()],
    };
    assert!(
        store
            .save_page("another-run", &source.id, &page_snapshot)
            .is_err()
    );
    store
        .save_page(&first.id, &source.id, &page_snapshot)
        .unwrap();
    let replaced = WebPage {
        paragraphs: vec!["网站的新版本".into()],
        ..page_snapshot.clone()
    };
    assert_eq!(
        store.save_page(&first.id, &source.id, &replaced).unwrap(),
        page_snapshot
    );
    let reply = format!("来源 [{}]。未知引用 [W0123456789ab-2]。", source.id);
    store.append_chat(&first.id, &reply).unwrap();
    store
        .finish_chat(&first.id, ChatStatus::Completed, "")
        .unwrap();
    request.request_id = Uuid::new_v4().to_string();
    request.expected_revision = store.snapshot().unwrap().revision;
    let second = store.begin_chat(request.clone(), "v".into()).unwrap().run;
    let tag = format!("[{}:P1]", source.id);
    let mut elsewhere = second.clone();
    elsewhere.session_id = Uuid::new_v4().to_string();
    assert_eq!(
        store
            .paragraph_context(&elsewhere, &tag, 3000)
            .unwrap_err()
            .code,
        "paragraph_missing"
    );
    elsewhere.session_id = second.session_id.clone();
    elsewhere.project_id = "elsewhere".into();
    assert!(store.paragraph_context(&elsewhere, &tag, 3000).is_err());
    assert!(store.paragraph_context(&second, &tag, 10).is_err());
    let text = store
        .paragraph_context(&second, &format!("{tag} {tag}"), 3000)
        .unwrap();
    assert_eq!(text.matches("选中的公开原文").count(), 1);
    assert!(!text.contains("未交付的第二段"));
    // 仅收到共享资料还不足以导出；必须在本轮助手发言中确实引用。
    assert_eq!(
        store.evidence_markdown(&second.id).unwrap_err().code,
        "evidence_empty"
    );
    store
        .append_chat(
            &second.id,
            &format!(
                "只在会话里展示的答复 [{}] {tag} [{}:P2]",
                source.id, source.id
            ),
        )
        .unwrap();
    let previous = connection.clone();
    connection.id = Uuid::new_v4().to_string();
    store
        .apply(Mutation {
            expected_revision: store.snapshot().unwrap().revision,
            command: Command::SetSearchConnection {
                connection: Some(connection.clone()),
            },
        })
        .unwrap();
    assert_eq!(
        store
            .record_agent_search(&second.id, &previous, "SQLite", &evidence)
            .unwrap_err()
            .code,
        "search_changed"
    );
    store.cancel_chat(&second.id).unwrap();
    assert_eq!(
        store
            .record_agent_search(&second.id, &previous, "SQLite", &evidence)
            .unwrap_err()
            .code,
        "cancelled"
    );
    drop(store);
    let store = Store::open(&path).unwrap();
    let direct = store.evidence_markdown(&first.id).unwrap();
    assert!(direct.contains("1970-01-01 00:01:40 UTC"));
    assert!(direct.contains(r"图例 \[SQLite\] \#\# &lt;示例&gt;"));
    assert!(direct.contains("(<https://example.org/a_(b)?q=one&amp;x=two>)"));
    assert!(!direct.contains("![图]") && !direct.contains("W0123456789ab-2"));
    let shared = store.evidence_markdown(&second.id).unwrap();
    assert!(shared.contains("W0123456789ab-1") && shared.contains("本轮引用"));
    assert!(!shared.contains("W0123456789ab-3") && !shared.contains("只在会话里展示的答复"));
    assert!(shared.ends_with('\n') && !shared.contains('\r'));
    assert!(shared.contains("选中的公开原文") && !shared.contains("未交付的第二段"));
    let page = store.chat_page(&first.session_id, None).unwrap();
    let verified = page
        .entries
        .iter()
        .find(|e| e.run_id == second.id && e.role == ChatRole::Assistant)
        .unwrap();
    assert_eq!(
        verified.paragraph_refs.as_deref(),
        Some([format!("{}:P1", source.id)].as_slice())
    );
    let answer = page
        .entries
        .iter()
        .find(|e| e.role == ChatRole::Assistant)
        .unwrap();
    assert_eq!(
        answer.citations.as_deref(),
        Some(std::slice::from_ref(&source))
    );
    assert!(
        store
            .chat_run(&second.id)
            .unwrap()
            .unwrap()
            .research
            .is_none()
    );
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened
            .cached_page(&first.id, &source.id)
            .unwrap()
            .as_ref(),
        Some(&page_snapshot)
    );
    assert_eq!(
        reopened.page_source(&first.id, &source.id).unwrap().1,
        source
    );
    assert_eq!(
        reopened
            .save_page(&first.id, &source.id, &page_snapshot)
            .unwrap(),
        page_snapshot
    );
}
