use super::input;
use hanaloom_core::*;

#[test]
fn export_uses_public_replies_safe_links_and_the_current_mcp_scope() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("chat.db")).unwrap();
    let mut start = input();
    start.session.members[0].prompt = "只供成员读取的说明".into();
    start.text = "不出现在分享文档中的提问".into();
    let search = SearchConnection {
        id: uuid::Uuid::new_v4().to_string(),
        provider: SearchProvider::Mwmbl,
        endpoint: "https://private.example.invalid/service".into(),
        credential_id: None,
        verified_at: Some(100),
    };
    start.expected_revision = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SetSearchConnection {
                connection: Some(search.clone()),
            },
        })
        .unwrap()
        .revision;
    let run = store.begin_chat(start.clone(), "test".into()).unwrap().run;
    assert!(
        store
            .conversation_document(&run.session_id)
            .unwrap()
            .parts
            .is_empty()
    );
    let source = |n, url: &str| WebSource {
        id: format!("W0123456789ab-{n}"),
        title: format!("资料 {n}"),
        url: url.into(),
        snippet: "仅检索片段".into(),
    };
    store
        .record_agent_search(
            &run.id,
            &search,
            "示例资料",
            &SearchEvidence {
                queries: vec![],
                partial: false,
                provider: search.provider,
                fetched_at: 100,
                sources: vec![
                    source(1, "https://docs.example.org/guide?q=one&lang=zh"),
                    source(2, "https://files.example.org/a?access_token=ticket-value"),
                ],
            },
        )
        .unwrap();
    let fake_key = format!("{}{}", "sk-", "illustrativeFixtureOnly");
    let public = format!(
        "公开结论\n\n只供成员读取的说明\n{fake_key}\nAuthorization: Bearer opaque-proof\napi_key=\"hidden words\"\nhttps://tester:my-pass@private.example.net/api\nhttps://private.example.invalid/service\nC:\\Local Test\\Private\\report.txt\n/home/test/private.txt\n\\\\local-host\\share\\internal.md\nfile:///C:/Another/secret.md\n-----BEGIN PRIVATE KEY-----\nprivate-block\n-----END PRIVATE KEY-----\n\n保留结语"
    );
    store.append_chat(&run.id, &public).unwrap();
    store
        .finish_chat(&run.id, ChatStatus::Completed, "隐藏的调试信息")
        .unwrap();
    let doc = store.conversation_document(&run.session_id).unwrap();
    let md = doc.markdown(None).unwrap();
    for hidden in [
        &*fake_key,
        "opaque-proof",
        "hidden words",
        "private-block",
        "my-pass",
        "private.example",
        "Private",
        "local-host",
        "private.txt",
        "Another",
        "ticket-value",
        "只供成员",
        "不出现在",
        "调试信息",
    ] {
        assert!(!md.contains(hidden), "文档带有不应分享的夹具内容");
    }
    for present in [
        "公开结论",
        "保留结语",
        "[资料 1](<https://docs.example.org/guide?q=one&amp;lang=zh>)",
        "1970-01-01 00:01:40 UTC",
        "地址已隐藏",
    ] {
        assert!(md.contains(present), "缺少公开内容 {present}");
    }
    let client = run.session_id.clone();
    assert_eq!(
        store
            .external_document(&client, None, None)
            .unwrap_err()
            .code,
        "mcp_access"
    );
    store
        .set_external_mcp_access(ExternalMcpAccess::ReadOnly)
        .unwrap();
    assert_eq!(
        store.external_document(&client, None, None).unwrap()["markdown"],
        md
    );
    let scope = Some(&[DocumentSection::Sources][..]);
    let subset = store.external_document(&client, scope, None).unwrap();
    assert_eq!(subset["markdown"], doc.markdown(scope).unwrap());
    assert!(!subset["markdown"].as_str().unwrap().contains("公开结论"));
    assert!(store.external_document("missing", None, None).is_err());
    store
        .apply(Mutation {
            expected_revision: store.snapshot().unwrap().revision,
            command: Command::SetSessionArchived {
                session_id: run.session_id.clone(),
                archived: true,
            },
        })
        .unwrap();
    assert_eq!(
        store.external_document(&client, None, None).unwrap()["markdown"],
        md
    );
    store
        .set_external_mcp_access(ExternalMcpAccess::Off)
        .unwrap();
    assert!(store.external_document(&client, None, None).is_err());
    assert_eq!(
        store
            .conversation_document(&run.session_id)
            .unwrap()
            .markdown(None)
            .unwrap(),
        md
    );
}
