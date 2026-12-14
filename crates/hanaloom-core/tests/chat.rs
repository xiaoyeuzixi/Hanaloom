use hanaloom_core::*;
use uuid::Uuid;

#[path = "chat/document.rs"]
mod document;
#[path = "chat/external.rs"]
mod external;
#[path = "chat/history_search.rs"]
mod history_search;
#[path = "chat/peers.rs"]
mod peers;
#[path = "chat/research.rs"]
mod research;
#[path = "chat/work.rs"]
mod work;

fn id() -> String {
    Uuid::new_v4().to_string()
}

fn input() -> ChatStart {
    ChatStart {
        retry_of: None,
        image_ids: vec![],
        request_id: id(),
        expected_revision: 0,
        session: Session {
            id: id(),
            title: "中文会话".into(),
            project_id: String::new(),
            archived: false,
            members: vec![Member {
                mcp_ids: None,
                bindings: vec![],
                id: id(),
                name: "助手".into(),
                runtime: RuntimeKind("codex".into()),
                prompt: "使用中文".into(),
                reasoning: ReasoningEffort::OfficialDefault,
                permission: PermissionMode::Workspace,
                model: None,
                native_model: None,
            }],
        },
        text: "第一条问题".into(),
    }
}

fn current(store: &Store, mut message: ChatStart) -> ChatStart {
    message.expected_revision = store.snapshot().unwrap().revision;
    message
}

fn change(store: &mut Store, command: Command) -> Result<Snapshot, AppError> {
    store.apply(Mutation {
        expected_revision: store.snapshot()?.revision,
        command,
    })
}

fn next(store: &Store, original: &ChatStart, text: &str) -> ChatStart {
    current(
        store,
        ChatStart {
            request_id: id(),
            text: text.into(),
            image_ids: vec![],
            retry_of: None,
            ..original.clone()
        },
    )
}

fn db() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("chat.db")).unwrap();
    (dir, store)
}

#[test]
fn idempotency_checks_origin_content_revision_and_busy_session() {
    let (_dir, mut store) = db();
    let first = input();
    let receipt = store.begin_chat(first.clone(), "cli".into()).unwrap();
    assert!(receipt.created);
    assert!(
        !store
            .begin_chat(first.clone(), "cli".into())
            .unwrap()
            .created
    );
    assert!(
        !store
            .replay_chat(&first, RunOrigin::User)
            .unwrap()
            .unwrap()
            .created
    );
    let mut altered = first.clone();
    altered.text.push('!');
    assert_eq!(
        store.begin_chat(altered, "cli".into()).unwrap_err().code,
        "request_reused"
    );
    assert_eq!(
        store.begin_chat(input(), "cli".into()).unwrap_err().code,
        "conflict"
    );
    let again = next(&store, &first, "重复");
    assert_eq!(
        store.begin_chat(again, "cli".into()).unwrap_err().code,
        "chat_busy"
    );
    assert!(
        change(
            &mut store,
            Command::SaveSession {
                session: first.session.clone()
            }
        )
        .is_err()
    );
    assert_eq!(
        store
            .chat_page(&first.session.id, None)
            .unwrap()
            .entries
            .len(),
        1
    );
    assert_eq!(store.active_work_count().unwrap(), 1);
}

#[test]
fn image_claims_are_atomic_and_retries_reuse_only_the_original() {
    let (dir, mut store) = db();
    let png = include_bytes!("../../../app/src-tauri/icons/icon.png");
    let image = store.stage_chat_image("测试.png", png).unwrap();
    let abandoned = store.stage_chat_image("未发送.png", png).unwrap();
    store
        .clean_draft_images(std::slice::from_ref(&image.id))
        .unwrap();
    let mut turn = input();
    turn.image_ids = vec![image.id.clone(), abandoned.id];
    assert_eq!(
        store
            .begin_chat(turn.clone(), "cli".into())
            .unwrap_err()
            .code,
        "image_missing"
    );
    turn.image_ids.pop();
    let run = store.begin_chat(turn.clone(), "cli".into()).unwrap().run;
    assert_eq!(
        store.chat_image_data(&run.id, &image.id).unwrap().bytes,
        png
    );
    assert!(store.chat_image_data(&id(), &image.id).is_err());
    let mut retry = next(&store, &turn, "");
    retry.retry_of = Some(run.id.clone());
    assert!(store.prepare_chat_retry(&mut retry, None).is_err());
    store
        .finish_chat(&run.id, ChatStatus::Failed, "中断")
        .unwrap();
    store.prepare_chat_retry(&mut retry, None).unwrap();
    assert_eq!(retry.text, turn.text);
    assert_eq!(retry.image_ids, turn.image_ids);
    assert!(
        !store
            .retry_context(&retry, false)
            .unwrap()
            .contains(&turn.text)
    );
    let mut altered = retry.clone();
    altered.image_ids.clear();
    assert_eq!(
        store.begin_chat(altered, "cli".into()).unwrap_err().code,
        "retry_unavailable"
    );
    let retried = store.begin_chat(retry.clone(), "cli".into()).unwrap();
    assert!(retried.created);
    assert!(
        !store
            .begin_chat(retry.clone(), "cli".into())
            .unwrap()
            .created
    );
    drop(store);
    let store = Store::open(&dir.path().join("chat.db")).unwrap();
    assert_eq!(
        store
            .chat_image_data(&retry.request_id, &image.id)
            .unwrap()
            .bytes,
        png
    );
    let page = store.chat_page(&turn.session.id, None).unwrap();
    assert_eq!(page.entries.len(), 2);
    assert!(page.entries.iter().all(|e| e.images.len() == 1));
}

#[test]
fn long_replies_and_failed_previews_survive_reopening() {
    let (dir, mut store) = db();
    let first = input();
    let run = store.begin_chat(first.clone(), "cli".into()).unwrap().run;
    let reply = "核对".repeat(100_000) + "完成";
    assert!(store.append_chat(&run.id, &reply).unwrap());
    store
        .finish_chat(&run.id, ChatStatus::Completed, "已完成")
        .unwrap();
    let second = next(&store, &first, "另一项任务");
    let failed = store.begin_chat(second, "cli".into()).unwrap().run;
    let preview = "进度".repeat(100_000) + "暂停";
    store
        .finish_chat_with_preview(
            &failed.id,
            ChatStatus::Failed,
            "已中断",
            Some(&preview),
            None,
        )
        .unwrap();
    drop(store);

    let store = Store::open(&dir.path().join("chat.db")).unwrap();
    let page = store.chat_page(&first.session.id, None).unwrap();
    assert_eq!(page.entries.len(), 4);
    assert!(page.entries[1].text == reply);
    assert!(page.entries[3].text == preview);
    assert!(page.active_run.is_none());
}

#[test]
fn cancellation_wins_late_output_and_settlement_is_once_only() {
    let (dir, mut store) = db();
    let run = store.begin_chat(input(), "cli".into()).unwrap().run;
    assert!(store.chat_tool_progress(&run.id, "读取项目").unwrap());
    assert_eq!(
        store.chat_run(&run.id).unwrap().unwrap().message,
        "读取项目"
    );
    store.cancel_chat(&run.id).unwrap();
    assert!(!store.append_chat(&run.id, "晚到回复").unwrap());
    assert!(!store.chat_tool_progress(&run.id, "晚到进度").unwrap());
    let done = store
        .finish_chat_with_preview(
            &run.id,
            ChatStatus::Completed,
            "正常",
            Some("已公开片段"),
            None,
        )
        .unwrap();
    assert_eq!(done.status, ChatStatus::Cancelled);
    assert_eq!(
        store
            .finish_chat(&run.id, ChatStatus::Failed, "错误")
            .unwrap()
            .status,
        ChatStatus::Cancelled
    );
    let store = Store::open(&dir.path().join("chat.db")).unwrap();
    let page = store.chat_page(&run.session_id, None).unwrap();
    assert_eq!(page.entries.len(), 2);
    assert_eq!(page.entries[1].text, "已公开片段");
    assert!(page.active_run.is_none());
}

#[test]
fn retry_is_rejected_if_a_newer_message_arrives_during_preparation() {
    let (_dir, mut store) = db();
    let first = input();
    let run = store.begin_chat(first.clone(), "test".into()).unwrap().run;
    store
        .finish_chat(&run.id, ChatStatus::Failed, "失败")
        .unwrap();
    let mut retry = next(&store, &first, "");
    retry.retry_of = Some(run.id);
    store.prepare_chat_retry(&mut retry, None).unwrap();
    let later = next(&store, &first, "后续输入");
    let later = store.begin_chat(later, "test".into()).unwrap().run;
    store
        .finish_chat(&later.id, ChatStatus::Completed, "")
        .unwrap();
    let retry = current(&store, retry);
    assert_eq!(
        store.begin_chat(retry, "test".into()).unwrap_err().code,
        "retry_unavailable"
    );
}

#[test]
fn recovery_keeps_published_replies_and_complete_paginated_history() {
    let (dir, mut store) = db();
    let run = store.begin_chat(input(), "cli".into()).unwrap().run;
    for i in 0..103 {
        store.append_chat(&run.id, &format!("回复 {i}")).unwrap();
    }
    drop(store);
    let mut store = Store::open(&dir.path().join("chat.db")).unwrap();
    store.recover_chats().unwrap();
    store.recover_chats().unwrap();
    assert_eq!(
        store.chat_run(&run.id).unwrap().unwrap().status,
        ChatStatus::Interrupted
    );
    let mut cursor = None;
    let mut positions = vec![];
    loop {
        let page = store.chat_page(&run.session_id, cursor).unwrap();
        assert!(page.active_run.is_none());
        positions.extend(page.entries.iter().rev().map(|e| e.sequence));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(positions, (1..=104).rev().collect::<Vec<_>>());
    assert!(
        !serde_json::to_string(&store.snapshot().unwrap())
            .unwrap()
            .contains("回复 102")
    );
}

#[test]
fn disabled_tools_block_new_work_until_reenabled() {
    let (_dir, mut store) = db();
    let enable = |enabled| Command::SetToolEnabled {
        runtime_id: "codex".into(),
        enabled,
    };
    change(&mut store, enable(false)).unwrap();
    assert!(
        store
            .begin_chat(current(&store, input()), "cli".into())
            .is_err()
    );
    change(&mut store, enable(true)).unwrap();
    store
        .begin_chat(current(&store, input()), "cli".into())
        .unwrap();
    assert!(change(&mut store, enable(false)).is_err());
}
