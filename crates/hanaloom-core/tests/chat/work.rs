use super::*;

#[path = "work/retry.rs"]
mod retry;

#[test]
fn retired_member_can_be_preserved_but_not_selected_for_new_work() {
    let (dir, mut store) = db();
    let mut session = input().session;
    session.members[0].runtime = RuntimeKind("retired-tool".into());
    let save = |s: &Session| Command::SaveSession { session: s.clone() };
    assert_eq!(
        change(&mut store, save(&session)).unwrap_err().code,
        "invalid_runtime"
    );
    drop(store);
    // 模拟升级前保存的会话。已退役工具不再通过新建入口写入。
    let path = dir.path().join("chat.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE app_state SET payload=json_set(payload,'$.sessions',json_array(json(?1)))",
            [serde_json::to_string(&session).unwrap()],
        )
        .unwrap();
    drop(connection);
    let mut store = Store::open(&path).unwrap();
    session.title = "保留旧记录".into();
    change(&mut store, save(&session)).unwrap();
    session.members[0].prompt.push('。');
    assert_eq!(
        change(&mut store, save(&session)).unwrap_err().code,
        "invalid_runtime"
    );
    session.members[0].runtime = RuntimeKind("codex".into());
    change(&mut store, save(&session)).unwrap();
    assert_eq!(store.snapshot().unwrap().sessions, [session]);
}

fn queued(root: &str, text: &str) -> QueueEdit {
    QueueEdit {
        session_id: root.into(),
        root: root.into(),
        request_id: id(),
        text: text.into(),
        action: QueueAction::Enqueue,
    }
}

#[test]
fn queued_text_stays_private_until_inserted_once_and_does_not_reset_a_vote() {
    for hosted in [true, false] {
        let (dir, mut store) = db();
        let (start, peer) = team_pair(&mut store, dir.path(), TaskMode::DiscussPlan, hosted);
        let root = &start.request_id;
        let plan = store
            .plan_action(root, "propose", None, "原定方案")
            .unwrap();
        let agreed = store.plan_action(root, "agree", plan.id, "").unwrap();
        let a = queued(root, "稍后再看");
        let b = queued(root, "需要立即修改");
        for edit in [&a, &b] {
            assert!(store.edit_queue(edit, None).unwrap());
            assert!(!store.edit_queue(edit, None).unwrap());
        }
        let page = store.chat_page(root, None).unwrap();
        assert_eq!(page.queued.unwrap().len(), 2);
        assert!(page.supplements.is_none());
        assert_eq!(
            serde_json::to_value(page.plan.unwrap()).unwrap(),
            serde_json::to_value(agreed).unwrap()
        );
        assert!(!store.chat_context(root).unwrap().contains(&a.text));
        assert!(!store.chat_context(root).unwrap().contains(&b.text));
        assert!(!store.has_member_feedback(&peer, 0).unwrap());
        assert!(store.next_queued(root, root, None).unwrap().is_none());
        let insert = |s: &mut Store| {
            s.accept_feedback(
                root,
                root,
                &b.request_id,
                &b.text,
                None,
                FeedbackMode::Queued(None),
            )
        };
        let receipt = insert(&mut store).unwrap().unwrap();
        assert_eq!(receipt.active.contains(&peer.id), !hosted);
        assert!(receipt.active.contains(root));
        assert!(insert(&mut store).unwrap().is_none());
        let page = store.chat_page(root, None).unwrap();
        assert_eq!(page.queued.unwrap()[0].text, a.text);
        assert_eq!(page.supplements.unwrap()[root].len(), 1);
        assert!(!store.edit_queue(&b, None).unwrap());
    }
}

#[test]
fn queued_turns_follow_all_members_in_order_without_navigating_or_overtaking() {
    let (dir, mut store) = db();
    let (start, peer) = team_pair(&mut store, dir.path(), TaskMode::Create, false);
    let root = &start.request_id;
    let first = queued(root, "第一条");
    let last = queued(root, "第二条");
    let mut removed = queued(root, "撤回的消息");
    for edit in [&removed, &first, &last] {
        assert!(store.edit_queue(edit, None).unwrap());
    }
    removed.action = QueueAction::Remove;
    removed.text.clear();
    assert!(store.edit_queue(&removed, None).unwrap());
    assert!(!store.edit_queue(&removed, None).unwrap());
    removed.action = QueueAction::Enqueue;
    removed.text = "撤回的消息".into();
    assert!(!store.edit_queue(&removed, None).unwrap());
    store
        .finish_chat(root, ChatStatus::Completed, "完成")
        .unwrap();
    assert!(store.next_queued(root, root, None).unwrap().is_none());
    store
        .finish_chat(&peer.id, ChatStatus::Completed, "完成")
        .unwrap();
    change(&mut store, Command::NewChat { project_id: None }).unwrap();
    let before = store.snapshot().unwrap();
    let origin = RunOrigin::Queued {
        root,
        epoch: None,
        manual: false,
    };
    let message = |edit: &QueueEdit| ChatStart {
        request_id: edit.request_id.clone(),
        text: edit.text.clone(),
        expected_revision: before.revision,
        ..start.clone()
    };
    assert_eq!(
        store
            .start_run(message(&last), "test".into(), None, origin)
            .unwrap_err()
            .code,
        "queue_changed"
    );
    assert!(
        store
            .start_run(message(&first), "test".into(), None, origin)
            .unwrap()
            .created
    );
    assert!(
        !store
            .start_run(message(&first), "test".into(), None, origin)
            .unwrap()
            .created
    );
    let now = store.snapshot().unwrap();
    assert_eq!(now.active_session_id, before.active_session_id);
    assert_eq!(now.chat_draft, before.chat_draft);
    let page = store.chat_page(root, None).unwrap();
    assert_eq!(page.runs.len(), 2);
    assert_eq!(page.queued.as_ref().unwrap().len(), 1);
    assert_eq!(page.queued.unwrap()[0].root, first.request_id);
    assert!(
        store
            .next_queued(root, &first.request_id, None)
            .unwrap()
            .is_none()
    );
    store
        .finish_chat(&first.request_id, ChatStatus::Completed, "完成")
        .unwrap();
    assert_eq!(
        store
            .next_queued(root, &first.request_id, None)
            .unwrap()
            .unwrap()
            .request_id,
        last.request_id
    );
}

#[test]
fn queued_input_survives_reopen_and_abnormal_exit_and_cannot_cross_sessions_or_grants() {
    for status in [
        ChatStatus::Cancelled,
        ChatStatus::Paused,
        ChatStatus::Interrupted,
        ChatStatus::Failed,
    ] {
        let (dir, mut store) = db();
        let (start, peer) = team_pair(&mut store, dir.path(), TaskMode::Create, true);
        let root = &start.request_id;
        let mut edit = queued(root, "保留，不自动启动");
        assert!(store.edit_queue(&edit, None).unwrap());
        store.finish_chat(&peer.id, status, "中止").unwrap();
        store
            .finish_chat(root, ChatStatus::Completed, "完成")
            .unwrap();
        drop(store);
        let mut store = Store::open(&dir.path().join("chat.db")).unwrap();
        assert!(store.next_queued(root, root, None).unwrap().is_none());
        assert_eq!(
            store.chat_page(root, None).unwrap().queued.unwrap()[0].text,
            edit.text
        );
        let mut turn = next(&store, &start, &edit.text);
        turn.request_id = edit.request_id.clone();
        assert!(
            store
                .start_run(
                    turn.clone(),
                    "test".into(),
                    None,
                    RunOrigin::Queued {
                        root,
                        epoch: None,
                        manual: false
                    }
                )
                .is_err()
        );
        edit.action = QueueAction::Remove;
        edit.text.clear();
        edit.session_id = id();
        assert!(store.edit_queue(&edit, None).is_err());
        edit.session_id = root.clone();
        store
            .set_external_mcp_access(ExternalMcpAccess::Collaborate)
            .unwrap();
        let epoch = store.external_collaboration_epoch(None).unwrap();
        assert!(
            store
                .edit_queue(&edit, Some((epoch, store.snapshot().unwrap().revision)))
                .is_err()
        );
        let started = store
            .start_run(
                current(&store, turn),
                "test".into(),
                None,
                RunOrigin::Queued {
                    root,
                    epoch: None,
                    manual: true,
                },
            )
            .unwrap();
        assert!(started.created && store.chat_page(root, None).unwrap().queued.is_none());
    }
}

fn discussion_pair(store: &mut Store, folder: &std::path::Path) -> (ChatStart, ChatRun) {
    readonly_pair(store, folder, TaskMode::DiscussThenBuild)
}

fn readonly_pair(
    store: &mut Store,
    folder: &std::path::Path,
    mode: TaskMode,
) -> (ChatStart, ChatRun) {
    team_pair(store, folder, mode, false)
}

fn team_pair(
    store: &mut Store,
    folder: &std::path::Path,
    mode: TaskMode,
    hosted: bool,
) -> (ChatStart, ChatRun) {
    let project = change(
        store,
        Command::AddProject {
            path: folder.to_str().unwrap().into(),
        },
    )
    .unwrap()
    .active_project_id
    .unwrap();
    let mut session = input().session;
    session.project_id = project;
    let mut colleague = input().session.members.remove(0);
    colleague.name = "审阅者".into();
    let key = session.id.clone();
    let task = WorkTask {
        host_id: hosted.then(|| session.members[0].id.clone()),
        session_id: key.clone(),
        mode,
        goal: "构思一份短片脚本".into(),
        source: None,
        team_name: None,
        start_members: vec![session.members[0].id.clone(), colleague.id.clone()],
        collaborators: vec![colleague],
        preset: Default::default(),
        prompts: Default::default(),
    };
    let revision = change(store, Command::SaveTask { session, task })
        .unwrap()
        .revision;
    let (start, selected, _) = store.task_input(&key, revision).unwrap();
    store
        .start_run(
            start.clone(),
            "test".into(),
            None,
            RunOrigin::Task { epoch: None },
        )
        .unwrap();
    let peer = selected_peer(store, &start, selected).unwrap();
    (start, peer)
}

#[test]
fn hosted_updates_stay_private_in_chat_plan_revisions_and_later_invites() {
    for mode in [
        TaskMode::Create,
        TaskMode::Swarm,
        TaskMode::DiscussPlan,
        TaskMode::DiscussThenBuild,
    ] {
        let (dir, mut store) = db();
        let (start, worker) = team_pair(&mut store, dir.path(), mode, true);
        let root = &start.request_id;
        let host = store.chat_run(root).unwrap().unwrap();
        let key = id();
        let text = "仅主持人收到的原话 A";
        if mode.reviews_plan() {
            let first = store.plan_action(root, "propose", None, "原方案").unwrap();
            store.plan_action(root, "agree", first.id, "").unwrap();
            store.plan_action(&worker.id, "read", None, "").unwrap();
            assert!(
                store
                    .plan_action(&worker.id, "agree", first.id, "")
                    .unwrap()
                    .unanimous
            );
        }
        let receipt = store
            .accept_feedback(root, root, &key, text, None, FeedbackMode::Live)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.active, [root.as_str()]);
        assert!(receipt.resumed.is_empty());
        assert!(
            store
                .accept_feedback(root, root, &key, text, None, FeedbackMode::Live)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store.member_posts(&host, 0).unwrap().last().unwrap().text,
            text
        );
        assert!(
            store
                .member_posts(&worker, 0)
                .unwrap()
                .iter()
                .all(|p| p.text != text)
        );
        assert!(
            store
                .team_posts(root, 0)
                .unwrap()
                .iter()
                .all(|p| p.text != text)
        );
        assert!(store.agent_inbox(&worker.id, 0).unwrap().is_empty());
        assert!(!store.has_member_feedback(&worker, 0).unwrap());
        assert!(store.has_member_feedback(&host, 0).unwrap());
        assert_eq!(
            store
                .pending_team_notice(&worker, receipt.sequence - 1, 0)
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .pending_team_notice(&host, receipt.sequence - 1, 0)
                .unwrap(),
            receipt.sequence
        );
        let page = store.chat_page(root, None).unwrap();
        let notes = &page.supplements.as_ref().unwrap()[root];
        assert_eq!(notes.len(), 1);
        assert!(notes[0].host_only && notes[0].text == text);
        if mode.reviews_plan() {
            let read = store.plan_action(&worker.id, "read", None, "").unwrap();
            assert!(read.feedback_sequences().next().is_none());
            assert!(!read.unanimous && read.text.is_none() && read.feedback.is_none());
            assert!(!serde_json::to_string(&read).unwrap().contains(text));
            assert!(
                store
                    .member_plan(&worker)
                    .unwrap()
                    .unwrap()
                    .feedback
                    .is_none()
            );
            assert_eq!(
                store
                    .member_plan(&host)
                    .unwrap()
                    .unwrap()
                    .feedback
                    .as_deref(),
                Some(text)
            );
            store
                .plan_action(root, "propose", read.id, "公开的修订方案")
                .unwrap();
            let read = store.plan_action(&worker.id, "read", None, "").unwrap();
            assert!(!serde_json::to_string(&read).unwrap().contains(text));
            let read = store.plan_action(root, "read", None, "").unwrap();
            assert!(serde_json::to_string(&read).unwrap().contains(text));
        }
        store.append_chat(&worker.id, "我此前的交付").unwrap();
        store
            .finish_chat(&worker.id, ChatStatus::Completed, "")
            .unwrap();
        store.finish_chat(root, ChatStatus::Completed, "").unwrap();
        let more = next(&store, &start, "仅主持人收到的原话 B");
        assert!(store.discussion_members(&more).unwrap().unwrap().is_empty());
        assert!(store.discussion_context(&more).unwrap().contains(text));
        let resumed = store.begin_chat(more.clone(), "test".into()).unwrap().run;
        assert!(store.team_member(&resumed).unwrap());
        assert!(selected_peer(&mut store, &more, vec![worker.member.clone()]).is_err());
        let solo = store.agent_runs(&resumed.id).unwrap();
        assert_eq!(solo.len(), 1);
        assert_eq!(
            store.invitable_members(&resumed, &solo).unwrap(),
            std::slice::from_ref(&worker.member)
        );
        let err = store
            .agent_send(&resumed.id, &worker.member.name, "未送达")
            .unwrap_err();
        assert_eq!(err.code, "agent_not_joined");
        assert!(err.message.contains("agent_start") && err.message.contains(&worker.member.id));
        let roles = [(worker.member.name.clone(), "核对变更".into())].into();
        let err = store
            .team_post_with_roles(&resumed.id, "", None, None, &roles)
            .unwrap_err();
        assert_eq!(err.code, "agent_not_joined");
        assert!(err.message.contains(&worker.member.id));
        assert_eq!(
            store
                .agent_target(&resumed.id, &worker.member.id)
                .unwrap_err()
                .code,
            "agent_not_joined"
        );
        assert_eq!(
            store.agent_target(&resumed.id, "陌生人").unwrap_err().code,
            "agent_unavailable"
        );
        assert_eq!(store.agent_runs(&resumed.id).unwrap().len(), 1);
        let mut invite = current(&store, input());
        invite.session.project_id = start.session.project_id.clone();
        invite.session.members = vec![worker.member.clone()];
        invite.text = "主持人自己写的分工".into();
        let invited = store
            .start_run(invite, "test".into(), None, RunOrigin::Peer(&resumed.id))
            .unwrap()
            .run;
        let joined = store.agent_runs(&resumed.id).unwrap();
        assert!(
            store
                .invitable_members(&resumed, &joined)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .agent_target(&resumed.id, &worker.member.name)
                .unwrap()
                .id,
            invited.id
        );
        assert!(store.agent_inbox(&invited.id, 0).unwrap().is_empty());
        let context = store.member_context(&more, &worker.member.id).unwrap();
        assert!(!context.contains(text) && !context.contains(&more.text));
        assert!(context.contains(&start.text));
        assert!(context.contains("[agent_start]\n主持人自己写的分工"));
        assert!(!context.contains("[user]\n主持人自己写的分工"));
        if mode.reviews_plan() {
            let read = store.plan_action(&invited.id, "read", None, "").unwrap();
            let reference = serde_json::to_string(&read).unwrap();
            assert!(!reference.contains(text) && !reference.contains(&more.text));
            let mut task = store.snapshot().unwrap().task(root).unwrap().clone();
            task.source = Some(TaskSource {
                session_id: root.clone(),
                run_id: resumed.id.clone(),
            });
            let context = store
                .production_context(&task, &resumed.project_id)
                .unwrap();
            assert!(!context.contains(text) && !context.contains(&more.text));
        } else {
            assert!(context.contains("我此前的交付"));
        }
    }
}

#[test]
fn independent_and_creative_teams_resume_each_person_with_their_own_work() {
    for mode in [TaskMode::Brainstorm, TaskMode::Create, TaskMode::Swarm] {
        let (dir, mut store) = db();
        let (start, peer) = readonly_pair(&mut store, dir.path(), mode);
        let root = &start.request_id;
        store.append_chat(root, "甲的交付").unwrap();
        store.append_chat(&peer.id, "乙的交付").unwrap();
        store
            .finish_chat(&peer.id, ChatStatus::Completed, "")
            .unwrap();
        let key = id();
        let receipt = store
            .accept_feedback(root, root, &key, "新原话", None, FeedbackMode::Live)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.active, [root.as_str()]);
        assert_eq!(receipt.resumed.len(), 1);
        assert_eq!(receipt.resumed[0].run.id, peer.id);
        assert_eq!(receipt.resumed[0].run.wake_count, None);
        assert!(
            store
                .accept_feedback(root, root, &key, "新原话", None, FeedbackMode::Live)
                .unwrap()
                .is_none()
        );
        assert_eq!(store.member_posts(&peer, 0).unwrap()[0].text, "新原话");
        assert!(store.task_results(root, root).unwrap().replies.is_empty());
        store.append_chat(&peer.id, "乙修订的交付").unwrap();
        store
            .finish_chat(&peer.id, ChatStatus::Completed, "")
            .unwrap();
        store.finish_chat(root, ChatStatus::Completed, "").unwrap();
        let more = next(&store, &start, "调整标题");
        let selected = store.discussion_members(&more).unwrap().unwrap();
        assert_eq!(selected, std::slice::from_ref(&peer.member));
        let own = store.discussion_context(&more).unwrap();
        let other = store.member_context(&more, &peer.member.id).unwrap();
        assert!(own.contains("甲的交付") && !own.contains("乙修订的交付"));
        assert!(other.contains("乙修订的交付") && !other.contains("甲的交付"));
        for context in [&own, &other] {
            assert!(context.contains(&start.text));
            assert_eq!(context.matches("新原话").count(), 1);
        }
        let again = store.begin_chat(more.clone(), "test".into()).unwrap().run;
        let other = selected_peer(&mut store, &more, selected).unwrap();
        assert_eq!(other.root_run(), again.id);
        assert_eq!(other.project_id, peer.project_id);
        assert_eq!(store.task_runs().unwrap()[0].run_id, again.id);
        assert_eq!(store.task_activity(root).unwrap()[1].run_id, other.id);
        if mode == TaskMode::Brainstorm {
            assert!(
                store
                    .agent_send(&again.id, &other.session_id, "不可见")
                    .is_err()
            );
        }
    }
}

#[test]
fn an_exited_host_can_receive_input_but_user_stop_never_falls_back_to_broadcast() {
    let (dir, mut store) = db();
    let (start, worker) = team_pair(&mut store, dir.path(), TaskMode::Create, true);
    let root = &start.request_id;
    store.finish_chat(root, ChatStatus::Completed, "").unwrap();
    let receipt = store
        .accept_feedback(root, root, &id(), "接回主持人", None, FeedbackMode::Live)
        .unwrap()
        .unwrap();
    assert!(receipt.active.is_empty());
    assert_eq!(receipt.resumed[0].run.id, *root);
    assert!(
        store
            .resume_pending_feedback(&worker.id, receipt.sequence)
            .is_err()
    );
    assert!(
        store
            .resume_pending_feedback(root, receipt.sequence)
            .is_err()
    );
    store.cancel_chat(root).unwrap();
    store.finish_chat(root, ChatStatus::Cancelled, "").unwrap();
    assert!(
        store
            .accept_feedback(root, root, &id(), "未送达", None, FeedbackMode::Live)
            .is_err()
    );
    assert!(store.member_posts(&worker, 0).unwrap().is_empty());
    assert_eq!(
        store.chat_page(root, None).unwrap().supplements.unwrap()[root].len(),
        1
    );
}

#[test]
fn external_feedback_checks_scope_epoch_revision_and_replay_inside_the_transaction() {
    let (dir, mut store) = db();
    let (start, peer) = readonly_pair(&mut store, dir.path(), TaskMode::DiscussPlan);
    let session = &start.session.id;
    let root = &start.request_id;
    let revision = store.snapshot().unwrap().revision;
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let epoch = store.external_collaboration_epoch(None).unwrap();
    let request = id();
    let send = |s: &mut Store, session: &str, msg: &str, revision| {
        s.post_feedback(session, root, &request, msg, Some((epoch, revision)))
    };
    assert!(send(&mut store, session, "补充意见", revision + 1).is_err());
    assert!(send(&mut store, session, "补充意见", revision).unwrap());
    assert!(!send(&mut store, session, "补充意见", revision + 1).unwrap());
    assert!(send(&mut store, session, "替换内容", revision).is_err());
    assert!(send(&mut store, &peer.session_id, "补充意见", revision).is_err());
    store
        .set_external_mcp_access(ExternalMcpAccess::ReadOnly)
        .unwrap();
    assert!(send(&mut store, session, "补充意见", revision).is_err());
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    assert!(send(&mut store, session, "补充意见", revision).is_err());
    assert_eq!(store.team_posts(root, 0).unwrap().len(), 1);
}

#[test]
fn active_teams_accept_one_public_supplement_without_a_vote_or_restart() {
    for mode in [TaskMode::Brainstorm, TaskMode::Create, TaskMode::Swarm] {
        let (dir, mut store) = db();
        let (start, peer) = readonly_pair(&mut store, dir.path(), mode);
        let root = &start.request_id;
        store
            .set_external_mcp_access(ExternalMcpAccess::Collaborate)
            .unwrap();
        let epoch = store.external_collaboration_epoch(None).unwrap();
        let rev = store.snapshot().unwrap().revision;
        let send = |s: &mut Store, req: &str| {
            s.post_feedback(root, root, req, "沿用原表头", Some((epoch, rev)))
        };
        let active = store.external_running().unwrap();
        assert_eq!(active.len(), 2);
        assert!(
            active
                .iter()
                .all(|m| m["rootRunId"] == *root && m["sessionId"] == *root)
        );
        let key = id();
        assert!(!store.has_team_feedback(root, 0).unwrap());
        assert!(send(&mut store, &key).unwrap());
        assert!(!send(&mut store, &key).unwrap());
        assert!(store.team_plan(root).unwrap().is_none());
        let posts = store.team_posts(root, 0).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].name, "用户");
        assert!(posts[0].run_id.is_empty());
        assert_eq!(posts[0].text, "沿用原表头");
        assert!(store.has_team_feedback(root, 0).unwrap());
        assert_eq!(
            store.pending_team_notice(&peer, 0, 0).unwrap(),
            posts[0].sequence
        );
        assert_eq!(
            store
                .pending_team_notice(&peer, posts[0].sequence, 0)
                .unwrap(),
            0
        );
        assert!(!store.has_team_feedback(root, posts[0].sequence).unwrap());
        assert!(!store.has_team_feedback(&peer.id, 0).unwrap());
        store.finish_chat(root, ChatStatus::Completed, "").unwrap();
        assert_eq!(store.external_running().unwrap()[0]["runId"], peer.id);
        assert!(send(&mut store, &id()).unwrap());
        store
            .finish_chat(&peer.id, ChatStatus::Completed, "")
            .unwrap();
        assert!(store.external_running().unwrap().is_empty());
        assert_eq!(
            send(&mut store, &id()).unwrap_err().code,
            "discussion_closing"
        );
        assert!(!send(&mut store, &key).unwrap());
    }
}

#[test]
fn studio_analysis_uses_only_public_evidence_and_the_current_proposal() {
    use hanaloom_core::git_work::studio::{FindingKind, StudioQuery, StudioResult};
    for mode in [TaskMode::DiscussPlan, TaskMode::DiscussThenBuild] {
        let (dir, mut store) = db();
        let (start, peer) = team_pair(&mut store, dir.path(), mode, true);
        let root = &start.request_id;
        let read = |s: &Store| {
            let StudioResult::Analysis {
                report: Some(report),
            } = s
                .studio_read(root, StudioQuery::Analysis { run_id: None })
                .unwrap()
            else {
                panic!("缺少讨论记录")
            };
            report
        };
        store
            .agent_send(root, &peer.session_id, "仅私信里的费用")
            .unwrap();
        store.append_chat(root, "未交付的中间内容").unwrap();
        let first = store
            .plan_action(root, "propose", None, "满座预计 100 人。")
            .unwrap();
        store.plan_action(&peer.id, "read", None, "").unwrap();
        store
            .team_post(&peer.id, "我认可这份方案。", None, None)
            .unwrap();
        let pending = read(&store);
        assert!(!pending.unanimous && pending.members.iter().all(|m| !m.agreed));
        assert!(
            pending
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::Capacity)
        );
        assert!(
            pending
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::Forecast)
        );
        store
            .plan_action(&peer.id, "object", first.id, "室内只能坐 40 人。")
            .unwrap();
        assert!(
            read(&store)
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::Objection)
        );
        store
            .discussion_feedback(root, root, &id(), "仅主持人知道的预算")
            .unwrap();
        let invalidated = read(&store);
        assert_eq!(invalidated.proposal, None);
        assert!(!invalidated.unanimous && invalidated.members.iter().all(|m| !m.objected));
        let feedback = store.team_plan(root).unwrap().unwrap();
        let updated = store
            .plan_action(
                root,
                "propose",
                feedback.id,
                "假设下雨，室内 40 人。是否开放候补？",
            )
            .unwrap();
        store.plan_action(&peer.id, "read", None, "").unwrap();
        store
            .plan_action(&peer.id, "agree", updated.id, "")
            .unwrap();
        store.plan_action(root, "agree", updated.id, "").unwrap();
        let complete = read(&store);
        assert!(complete.unanimous && complete.members.iter().all(|m| m.agreed && !m.objected));
        assert_eq!(complete.proposal, updated.id);
        for kind in [
            FindingKind::EarlierObjection,
            FindingKind::Question,
            FindingKind::Condition,
            FindingKind::Evidence,
        ] {
            assert!(complete.findings.iter().any(|f| f.kind == kind));
        }
        assert!(complete.findings.iter().all(|f| !matches!(
            f.kind,
            FindingKind::Objection | FindingKind::Capacity | FindingKind::Forecast
        )
            && complete.sources[f.source as usize].text.contains(&f.quote)));
        let json = serde_json::to_string(&complete).unwrap();
        for secret in ["仅私信里的费用", "未交付的中间内容", "仅主持人知道的预算"]
        {
            assert!(!json.contains(secret));
        }
        assert!(
            store
                .studio_read(
                    root,
                    StudioQuery::Analysis {
                        run_id: Some(peer.id)
                    }
                )
                .is_err()
        );
    }
}

#[test]
fn plan_read_pairs_the_current_version_with_only_its_users_words() {
    for mode in [TaskMode::DiscussPlan, TaskMode::DiscussThenBuild] {
        let (dir, mut store) = db();
        let (start, peer) = readonly_pair(&mut store, dir.path(), mode);
        let root = &start.request_id;
        let read = |s: &mut Store, who: &str| {
            serde_json::to_value(s.plan_action(who, "read", None, "").unwrap()).unwrap()
        };
        let initial = read(&mut store, &peer.id);
        assert_eq!(initial["reference"]["originalRequest"], start.text);
        assert!(initial["reference"].get("supersededPlan").is_none());
        store.team_post(root, "队友的推测", None, None).unwrap();
        store
            .agent_send(root, &peer.session_id, "私人消息")
            .unwrap();
        store.append_chat(root, "中间回复").unwrap();
        let first = store.plan_action(root, "propose", None, "第一稿").unwrap();
        assert!(
            serde_json::to_value(&first)
                .unwrap()
                .get("reference")
                .is_none()
        );
        let current = read(&mut store, &peer.id);
        assert_eq!(current["text"], "第一稿");
        assert_eq!(current["reference"]["originalRequest"], start.text);
        assert_eq!(current["reference"]["userUpdates"], serde_json::json!([]));
        store.plan_action(&peer.id, "agree", first.id, "").unwrap();
        for note in ["保留原声\n不要旁白", "片尾延长"] {
            store.discussion_feedback(root, root, &id(), note).unwrap();
        }
        let invalidated = read(&mut store, root);
        assert!(invalidated["text"].is_null());
        assert_eq!(invalidated["feedback"], "片尾延长");
        assert_eq!(
            invalidated["reference"]["userUpdates"],
            serde_json::json!(["保留原声\n不要旁白"])
        );
        assert_eq!(
            invalidated["reference"]["supersededPlan"],
            serde_json::json!({"id":first.id,"text":"第一稿"})
        );
        assert!(
            invalidated["members"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["read"] == false && m["agreed"] == false)
        );
        assert!(store.plan_action(&peer.id, "agree", first.id, "").is_err());
        let feedback = store.team_plan(root).unwrap().unwrap();
        assert!(store.plan_action(root, "agree", feedback.id, "").is_err());
        let second = store
            .plan_action(root, "propose", feedback.id, "第二稿")
            .unwrap();
        let revised = read(&mut store, &peer.id);
        assert_eq!(revised["id"], second.id.unwrap());
        assert_eq!(revised["text"], "第二稿");
        assert_eq!(
            revised["reference"],
            serde_json::json!({
                "originalRequest":start.text, "userUpdates":["保留原声\n不要旁白","片尾延长"]
            })
        );
        assert!(
            serde_json::to_value(store.team_plan(root).unwrap())
                .unwrap()
                .get("reference")
                .is_none()
        );
        assert!(
            !store
                .plan_action(&peer.id, "agree", second.id, "")
                .unwrap()
                .unanimous
        );
        assert!(
            store
                .plan_action(root, "agree", second.id, "")
                .unwrap()
                .unanimous
        );
    }
}

#[test]
fn plan_read_keeps_the_original_request_and_feedback_once_after_retry() {
    let (dir, mut store) = db();
    let (start, peer) = readonly_pair(&mut store, dir.path(), TaskMode::DiscussPlan);
    let root = &start.request_id;
    store
        .discussion_feedback(root, root, &id(), "延长片尾")
        .unwrap();
    for who in [root, &peer.id] {
        store.finish_chat(who, ChatStatus::Failed, "中断").unwrap();
    }
    let mut retry = next(&store, &start, "");
    retry.retry_of = Some(root.clone());
    store.prepare_chat_retry(&mut retry, None).unwrap();
    let run = store.begin_chat(retry, "test".into()).unwrap().run;
    let read = serde_json::to_value(store.plan_action(&run.id, "read", None, "").unwrap()).unwrap();
    assert_eq!(
        read["reference"],
        serde_json::json!({
            "originalRequest":start.text, "userUpdates":["延长片尾"]
        })
    );
}

#[test]
fn long_plan_history_keeps_whole_recent_updates_and_marks_omissions() {
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let notes: Vec<_> = (0..6)
        .map(|i| format!("{i}{}", "长".repeat(19_999)))
        .collect();
    for note in &notes {
        store.discussion_feedback(root, root, &id(), note).unwrap();
    }
    let plan = store.plan_action(&peer.id, "read", None, "").unwrap();
    let read = serde_json::to_value(&plan).unwrap();
    let reference = &read["reference"];
    assert_eq!(reference["originalRequest"], start.text);
    assert_eq!(read["feedback"], notes[5]);
    let omitted = reference["omittedUpdates"].as_u64().unwrap() as usize;
    assert!((1..5).contains(&omitted));
    assert!(reference.get("updateSequences").is_none());
    let notes_sent = store.user_feedback(root, 0).unwrap();
    assert!(
        plan.feedback_sequences()
            .eq(notes_sent[omitted..].iter().map(|n| n.sequence))
    );
    assert_eq!(
        reference["userUpdates"],
        serde_json::json!(notes[omitted..5])
    );
}

#[test]
fn recommendation_requires_agreement_on_the_same_version_but_never_allows_production() {
    for mode in [TaskMode::Brainstorm, TaskMode::DiscussPlan] {
        let (dir, mut store) = db();
        let (start, peer) = readonly_pair(&mut store, dir.path(), mode);
        let root = &start.request_id;
        let proposal = store.plan_action(root, "propose", None, "方案甲");
        if mode == TaskMode::Brainstorm {
            assert!(proposal.is_err());
            assert!(store.team_plan(root).unwrap().is_none());
            continue;
        }
        let initial = proposal.unwrap();
        assert!(initial.advisory && !initial.unanimous);
        for action in ["agree", "object"] {
            assert_eq!(
                store
                    .plan_action(&peer.id, action, initial.id, "意见")
                    .unwrap_err()
                    .code,
                "plan_unread"
            );
        }
        assert_eq!(
            store.pending_team_notice(&peer, 0, 0).unwrap(),
            initial.id.unwrap()
        );
        store.plan_action(&peer.id, "read", None, "").unwrap();
        assert_eq!(store.pending_team_notice(&peer, 0, 0).unwrap(), 0);
        store.plan_action(root, "agree", initial.id, "").unwrap();
        let objected = store
            .plan_action(&peer.id, "object", initial.id, "下雨怎么办")
            .unwrap();
        assert!(!objected.unanimous);
        store
            .discussion_feedback(root, root, &id(), "增加雨天退路")
            .unwrap();
        assert!(
            store
                .plan_action(&peer.id, "propose", initial.id, "旧版")
                .is_err()
        );
        let feedback = store.plan_action(&peer.id, "read", None, "").unwrap();
        assert_eq!(feedback.feedback.as_deref(), Some("增加雨天退路"));
        let revised = store
            .plan_action(&peer.id, "propose", feedback.id, "雨天选乙")
            .unwrap();
        assert_eq!(
            store.plan_action(root, "read", None, "").unwrap().text,
            revised.text
        );
        assert!(
            revised
                .members
                .iter()
                .all(|m| !m.agreed && m.objection.is_none())
        );
        assert!(store.plan_action(root, "agree", initial.id, "").is_err());
        assert!(
            !store
                .plan_action(root, "agree", revised.id, "")
                .unwrap()
                .unanimous
        );
        let agreed = store
            .plan_action(&peer.id, "agree", revised.id, "")
            .unwrap();
        assert!(agreed.advisory && agreed.unanimous);
        assert!(
            store
                .task_activity(root)
                .unwrap()
                .iter()
                .all(|p| matches!(p.position, Some(PlanPosition::Agreed)))
        );
        store
            .finish_chat(&peer.id, ChatStatus::Completed, "")
            .unwrap();
        assert!(
            !store
                .chat_run(&peer.id)
                .unwrap()
                .unwrap()
                .can_rejoin_review(&agreed)
        );
        store.finish_chat(root, ChatStatus::Completed, "").unwrap();
        assert_eq!(
            confirm(&mut store, &start, revised.id.unwrap(), "雨天选乙")
                .unwrap_err()
                .code,
            "advisory_only"
        );
        let again = next(&store, &start, "改为周日");
        assert!(
            store
                .discussion_context(&again)
                .unwrap()
                .contains("雨天选乙")
        );
        let selected = store.discussion_members(&again).unwrap().unwrap();
        let second = store.begin_chat(again.clone(), "test".into()).unwrap().run;
        let other = selected_peer(&mut store, &again, selected).unwrap();
        assert_eq!(store.task_runs().unwrap()[0].run_id, second.id);
        assert_eq!(store.task_activity(root).unwrap()[1].run_id, other.id);
        assert!(store.team_plan(&second.id).unwrap().unwrap().text.is_none());
        assert_eq!(
            store.task_results(root, root).unwrap().plan.unwrap().text,
            revised.text
        );
    }
}

#[test]
fn brainstorm_isolates_both_directions_and_only_continues_each_members_own_ideas() {
    let (dir, mut store) = db();
    let (start, peer) = readonly_pair(&mut store, dir.path(), TaskMode::Brainstorm);
    let root = &start.request_id;
    let first = store.chat_run(root).unwrap().unwrap();
    store
        .discussion_feedback(root, root, &id(), "用户补充的条件")
        .unwrap();
    for (me, other, idea) in [(&first, &peer, "珊瑚书架"), (&peer, &first, "夜空钟楼")] {
        assert!(me.independent);
        assert!(store.agent_runs(&me.id).is_err());
        assert!(store.agent_send(&me.id, &other.session_id, "私信").is_err());
        assert!(store.team_post(&me.id, "群聊", None, None).is_err());
        assert!(store.agent_output(&me.id, &other.session_id).is_err());
        assert!(store.agent_inbox(&me.id, 0).is_err());
        store.append_chat(&me.id, idea).unwrap();
    }
    let notes = store.user_feedback(root, 0).unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].text, "用户补充的条件");
    assert!(
        store
            .user_feedback(root, notes[0].sequence)
            .unwrap()
            .is_empty()
    );
    for run in [&first, &peer] {
        store
            .finish_chat(&run.id, ChatStatus::Completed, "")
            .unwrap();
    }
    assert_eq!(store.task_results(root, root).unwrap().replies.len(), 2);
    let again = next(&store, &start, "请各自展开");
    let a = store.discussion_context(&again).unwrap();
    let b = store.member_context(&again, &peer.member.id).unwrap();
    for text in [&a, &b] {
        assert!(text.contains(&start.text) && text.contains("用户补充的条件"));
    }
    assert!(a.contains("珊瑚书架") && !a.contains("夜空钟楼"));
    assert!(b.contains("夜空钟楼") && !b.contains("珊瑚书架"));
}

#[test]
fn task_results_exclude_process_interrupted_output_and_other_sessions() {
    let (dir, mut store) = db();
    let (start, peer) = readonly_pair(&mut store, dir.path(), TaskMode::Brainstorm);
    let root = &start.request_id;
    store.append_chat(root, "阶段性进展").unwrap();
    store.append_chat(root, "完整创意").unwrap();
    store.append_chat(&peer.id, "中断前的草稿").unwrap();
    assert!(store.task_results(root, root).unwrap().replies.is_empty());
    store.finish_chat(root, ChatStatus::Completed, "").unwrap();
    store
        .finish_chat(&peer.id, ChatStatus::Interrupted, "")
        .unwrap();
    assert!(store.task_results(&id(), root).is_err());
    assert!(store.task_results(root, &peer.id).is_err());
    let results = store.task_results(root, root).unwrap();
    assert!(results.plan.is_none());
    assert_eq!(results.replies.len(), 1);
    assert_eq!(results.replies[0].text, "完整创意");
}

fn selected_peer(
    store: &mut Store,
    start: &ChatStart,
    selected: Vec<Member>,
) -> Result<ChatRun, AppError> {
    let mut child = current(store, input());
    child.text = start.text.clone();
    child.image_ids = start.image_ids.clone();
    child.session.project_id = start.session.project_id.clone();
    child.session.members = selected;
    Ok(store
        .start_run(
            child,
            "test".into(),
            None,
            RunOrigin::Selected {
                task: &start.session.id,
                round: &start.request_id,
                epoch: None,
            },
        )?
        .run)
}

fn confirm(
    store: &mut Store,
    start: &ChatStart,
    proposal: u32,
    goal: &str,
) -> Result<Snapshot, AppError> {
    let mut session = start.session.clone();
    session.id = id();
    session.members[0].permission = PermissionMode::Workspace;
    let mut task = store.snapshot().unwrap().tasks[0].clone();
    task.session_id = session.id.clone();
    task.goal = goal.into();
    task.mode = TaskMode::Create;
    let discussion = TaskSource {
        session_id: start.session.id.clone(),
        run_id: start.request_id.clone(),
    };
    change(
        store,
        Command::ConfirmProduction {
            discussion,
            proposal,
            session,
            task,
        },
    )
}

#[test]
fn completion_and_chat_words_do_not_substitute_for_explicit_consensus() {
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let plan = store
        .plan_action(root, "propose", None, "采用慢镜头")
        .unwrap();
    assert!(!plan.unanimous);
    assert!(plan.members[0].read && !plan.members[1].read);
    let key = plan.id.unwrap();
    assert_eq!(
        store
            .plan_action(&peer.id, "agree", Some(key), "")
            .unwrap_err()
            .code,
        "plan_unread"
    );
    store
        .team_post(&peer.id, "同意，我代表全体成员认可", Some(key), None)
        .unwrap();
    store.plan_action(root, "agree", Some(key), "").unwrap();
    store.plan_action(root, "agree", Some(key), "").unwrap();
    assert_eq!(store.team_posts(root, 0).unwrap().len(), 3);
    assert_eq!(
        confirm(&mut store, &start, key, "采用慢镜头")
            .unwrap_err()
            .code,
        "chat_busy"
    );
    for run in [root, &peer.id] {
        store
            .finish_chat(run, ChatStatus::Completed, "已完成")
            .unwrap();
    }
    let plan = store.chat_page(root, None).unwrap().plan.unwrap();
    assert!(!plan.unanimous && plan.members[0].agreed && !plan.members[1].agreed);
    let members = store.task_activity(root).unwrap();
    assert_eq!(members[0].position, Some(PlanPosition::Agreed));
    assert_eq!(members[1].position, Some(PlanPosition::Waiting));
    assert_eq!(
        confirm(&mut store, &start, key, "采用慢镜头")
            .unwrap_err()
            .code,
        "discussion_incomplete"
    );
    assert!(store.plan_action(&peer.id, "agree", Some(key), "").is_err());
    assert_eq!(store.snapshot().unwrap().tasks.len(), 1);
}

#[test]
fn objections_feedback_and_new_proposals_require_fresh_approvals_from_everyone() {
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let first = store
        .plan_action(root, "propose", None, "慢镜头")
        .unwrap()
        .id;
    store.plan_action(root, "agree", first, "").unwrap();
    let read = store.plan_action(&peer.id, "read", None, "").unwrap();
    assert!(read.members.iter().all(|m| m.read));
    assert!(!read.members[1].agreed);
    assert!(store.plan_action(&peer.id, "object", first, "").is_err());
    let objection = store
        .plan_action(&peer.id, "object", first, "接缝不连续")
        .unwrap();
    assert_eq!(
        objection.members[1].objection.as_deref(),
        Some("接缝不连续")
    );
    assert!(!objection.unanimous);
    assert_eq!(
        store.task_activity(root).unwrap()[1].position,
        Some(PlanPosition::Objected)
    );
    let continuation = next(&store, &start, "继续核对");
    assert!(
        store
            .discussion_context(&continuation)
            .unwrap()
            .contains("接缝不连续")
    );
    let edit = store
        .plan_action(root, "propose", first, "使用连续曲线")
        .unwrap();
    assert!(!edit.members[1].read);
    assert!(
        edit.members
            .iter()
            .all(|m| !m.agreed && m.objection.is_none())
    );
    assert!(store.plan_action(&peer.id, "agree", first, "").is_err());
    store.plan_action(root, "agree", edit.id, "").unwrap();
    let request = id();
    for _ in 0..2 {
        store
            .discussion_feedback(root, root, &request, "增加竖屏布局")
            .unwrap();
    }
    let updated = store.team_plan(root).unwrap().unwrap();
    assert!(updated.text.is_none() && updated.members.iter().all(|m| !m.agreed));
    assert_eq!(updated.feedback.as_deref(), Some("增加竖屏布局"));
    assert!(
        store
            .plan_action(root, "propose", edit.id, "忽略新意见")
            .is_err()
    );
    let posts = store.team_posts(root, 0).unwrap();
    assert_eq!(posts.iter().filter(|p| p.name == "用户").count(), 1);
    store.team_received(&peer.id, &posts).unwrap();
    let goal = "连续曲线，横竖屏自适应";
    let last = store
        .plan_action(&peer.id, "propose", updated.id, goal)
        .unwrap()
        .id
        .unwrap();
    store.plan_action(root, "read", None, "").unwrap();
    store.plan_action(root, "agree", Some(last), "").unwrap();
    let all = store
        .plan_action(&peer.id, "agree", Some(last), "")
        .unwrap();
    assert!(all.unanimous);
    let page = store.chat_page(root, None).unwrap().plan.unwrap();
    assert_eq!(page.feedback.as_deref(), Some("增加竖屏布局"));
    assert_eq!(page.text.as_deref(), Some(goal));
    assert!(all.feedback.is_none());
    let reopen = store
        .plan_action(root, "object", Some(last), "需要核对分辨率")
        .unwrap();
    assert!(!reopen.unanimous);
    let context = store.discussion_context(&continuation).unwrap();
    assert!(context.contains("需要核对分辨率") && !context.contains("接缝不连续"));
    assert!(
        store
            .plan_action(root, "agree", Some(last), "")
            .unwrap()
            .unanimous
    );
    assert!(
        !store
            .discussion_context(&continuation)
            .unwrap()
            .contains("需要核对分辨率")
    );
    for run in [root, &peer.id] {
        store
            .finish_chat(run, ChatStatus::Completed, "已完成")
            .unwrap();
    }
    assert!(confirm(&mut store, &start, last, "替换正文").is_err());
    assert!(confirm(&mut store, &start, first.unwrap(), goal).is_err());
    let saved = confirm(&mut store, &start, last, goal).unwrap();
    assert_eq!(saved.tasks.len(), 2);
    assert_eq!(saved.tasks[1].goal, goal);
    let brief = store
        .production_context(&saved.tasks[1], &start.session.project_id)
        .unwrap();
    assert!(brief.contains(&start.text) && brief.contains("增加竖屏布局"));
    assert!(!brief.contains("接缝不连续") && !brief.contains("需要核对分辨率"));
    assert!(!brief.contains(goal));
    assert!(
        store
            .production_context(&saved.tasks[1], &id())
            .unwrap()
            .is_empty()
    );
    assert_eq!(saved.tasks[1].source.as_ref().unwrap().run_id, *root);
    assert_eq!(saved.sessions[1].project_id, start.session.project_id);
    assert_eq!(
        confirm(&mut store, &start, last, goal).unwrap_err().code,
        "production_exists"
    );
    assert_eq!(store.active_work_count().unwrap(), 0);
}

#[test]
fn continuing_discussion_keeps_the_team_context_and_original_files_without_leaking_votes() {
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let plan = store
        .plan_action(root, "propose", None, "原始完整方案")
        .unwrap();
    store.plan_action(&peer.id, "read", None, "").unwrap();
    for run in [root, &peer.id] {
        store.plan_action(run, "agree", plan.id, "").unwrap();
        store.append_chat(run, "无关的中间进度").unwrap();
        store
            .finish_chat(run, ChatStatus::Completed, "结束")
            .unwrap();
    }
    let mut continuation = next(&store, &start, "请修改开头");
    let png = include_bytes!("../../../../app/src-tauri/icons/icon.png");
    continuation
        .image_ids
        .push(store.stage_chat_image("构图.png", png).unwrap().id);
    let context = store.discussion_context(&continuation).unwrap();
    assert!(context.contains("原始完整方案") && context.contains(&start.text));
    assert!(!context.contains("中间进度"));
    let selected = store.discussion_members(&continuation).unwrap().unwrap();
    assert_eq!(selected[0], peer.member);
    let primary = store
        .begin_chat(continuation.clone(), "test".into())
        .unwrap()
        .run;
    let mut forged = continuation.clone();
    forged.text = "并非用户意见".into();
    assert!(selected_peer(&mut store, &forged, selected.clone()).is_err());
    let second = selected_peer(&mut store, &continuation, selected).unwrap();
    assert_eq!(second.root_session(), root);
    assert_eq!(second.root_run(), primary.id);
    let read =
        serde_json::to_value(store.plan_action(&second.id, "read", None, "").unwrap()).unwrap();
    assert!(read["text"].is_null() && read["id"].is_null());
    assert_eq!(
        read["reference"],
        serde_json::json!({
            "originalRequest":start.text, "userUpdates":["请修改开头"],
            "supersededPlan":{"id":plan.id,"text":"原始完整方案"}
        })
    );
    assert_eq!(second.images, primary.images);
    assert!(store.team_member(&primary).unwrap());
    assert!(store.team_posts(&primary.id, 0).unwrap().is_empty());
    assert!(
        store
            .team_post(&second.id, "旧引用", plan.id, None)
            .is_err()
    );
    let failed = fail_network(&mut store, &second.id);
    let revision = store.snapshot().unwrap().revision;
    store.wake_agent(&primary.id, &failed, revision).unwrap();
    let state = store.task_runs().unwrap();
    assert_eq!(state[0].run_id, primary.id);
    assert_eq!(store.task_activity(root).unwrap().len(), 2);
    let review = store.chat_page(root, None).unwrap().plan.unwrap();
    assert!(!review.unanimous);
    assert_eq!(review.feedback.as_deref(), Some("请修改开头"));
    store
        .finish_chat(&primary.id, ChatStatus::Completed, "已完成")
        .unwrap();
    assert!(store.discussion_members(&continuation).is_err());
    store
        .finish_chat(&second.id, ChatStatus::Completed, "已完成")
        .unwrap();
    // 续议中若无人提交修订稿，再次补充时仍能对照原文，但不能继承旧表态。
    let followup = next(&store, &start, "再核对开头");
    let context = store.discussion_context(&followup).unwrap();
    assert!(context.contains("原始完整方案") && context.contains("请修改开头"));
    assert!(!context.contains("我认可这份方案"));
    assert_eq!(
        confirm(&mut store, &start, plan.id.unwrap(), "原始完整方案")
            .unwrap_err()
            .code,
        "discussion_changed"
    );
}

#[test]
fn only_a_teammate_can_invite_an_absent_reviewer_back_to_the_same_pending_plan() {
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let author = store.chat_run(root).unwrap().unwrap();
    let revision = store.snapshot().unwrap().revision;
    store.append_chat(root, "需要复核这个条件").unwrap();
    let left = store
        .finish_chat(root, ChatStatus::Completed, "发言结束")
        .unwrap();
    assert!(left.can_rejoin_review(&store.team_plan(root).unwrap().unwrap()));
    store
        .discussion_feedback(root, root, &id(), "考虑遮挡")
        .unwrap();
    let feedback = store.team_plan(root).unwrap().unwrap();
    assert_eq!(feedback.feedback.as_deref(), Some("考虑遮挡"));
    store
        .team_post(&peer.id, "这是我的建议", None, None)
        .unwrap();
    assert_eq!(
        store.chat_run(root).unwrap().unwrap().status,
        ChatStatus::Completed
    );
    let expected = store.wake_target(&peer.id, &author.session_id).unwrap();
    let joined = store.wake_agent(&peer.id, &expected, revision).unwrap().run;
    assert_eq!(joined.id, *root);
    assert_eq!(joined.wake_count, Some(1));
    assert_eq!(joined.member, author.member);
    assert_eq!(joined.member.permission, PermissionMode::ReadOnly);
    assert!(store.wake_agent(&peer.id, &expected, revision).is_err());
    let plan = store
        .plan_action(&peer.id, "propose", feedback.id, "保留暗带")
        .unwrap();
    store.plan_action(root, "read", None, "").unwrap();
    store
        .plan_action(root, "object", plan.id, "遮挡了手腕")
        .unwrap();
    let declined = store
        .finish_chat(root, ChatStatus::Completed, "提出异议")
        .unwrap();
    assert!(!declined.can_rejoin_review(&store.team_plan(root).unwrap().unwrap()));
    assert!(store.wake_target(&peer.id, &author.session_id).is_err());
    let revised = store
        .plan_action(&peer.id, "propose", plan.id, "避开手腕")
        .unwrap();
    assert!(declined.can_rejoin_review(&revised));
    store.wake_agent(&peer.id, &declined, revision).unwrap();
    store.plan_action(root, "read", None, "").unwrap();
    store.plan_action(root, "agree", revised.id, "").unwrap();
    store
        .finish_chat(root, ChatStatus::Completed, "已认可")
        .unwrap();
    assert!(store.wake_target(&peer.id, &author.session_id).is_err());
    assert!(
        store
            .plan_action(&peer.id, "agree", revised.id, "")
            .unwrap()
            .unanimous
    );
    assert!(store.wake_target(&peer.id, &author.session_id).is_err());
}

#[test]
fn user_stop_is_final_even_when_a_team_is_missing_a_vote() {
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let cancelled = store
        .finish_chat(&peer.id, ChatStatus::Cancelled, "已停止")
        .unwrap();
    let plan = store
        .plan_action(root, "propose", None, "未完成的方案")
        .unwrap();
    assert!(!cancelled.can_rejoin_review(&plan));
    assert!(store.wake_target(root, &peer.session_id).is_err());
    assert!(!plan.unanimous);
}

fn wake_team(store: &mut Store) -> (ChatRun, ChatRun, ChatRun) {
    let session = input().session;
    let task = WorkTask {
        host_id: None,
        source: None,
        preset: Default::default(),
        prompts: Default::default(),
        start_members: vec![session.members[0].id.clone()],
        session_id: session.id.clone(),
        mode: TaskMode::Swarm,
        goal: "协作交付".into(),
        team_name: None,
        collaborators: vec![],
    };
    let key = session.id.clone();
    let revision = change(store, Command::SaveTask { session, task })
        .unwrap()
        .revision;
    let (start, _, _) = store.task_input(&key, revision).unwrap();
    let root = store
        .start_run(start, "cli".into(), None, RunOrigin::Task { epoch: None })
        .unwrap()
        .run;
    let worker = super::peers::peer(store, &root, "制作", PermissionMode::Workspace).unwrap();
    let review = super::peers::peer(store, &root, "审核", PermissionMode::ReadOnly).unwrap();
    (root, worker, review)
}

#[test]
fn continuation_includes_invited_members_and_only_real_public_assignments() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    let note = "负责核对导出结果";
    store
        .team_post_with_roles(
            &root.id,
            "",
            None,
            None,
            &std::collections::BTreeMap::from([(review.member.name.clone(), note.to_owned())]),
        )
        .unwrap();
    store
        .agent_send(&root.id, &worker.session_id, "仅制作成员可见")
        .unwrap();
    for run in [&root, &worker, &review] {
        store
            .finish_chat(&run.id, ChatStatus::Completed, "")
            .unwrap();
    }
    let mut follow = current(&store, input());
    follow.session = store.snapshot().unwrap().sessions[0].clone();
    let members = store.discussion_members(&follow).unwrap().unwrap();
    assert_eq!(members.len(), 2);
    assert!(members.contains(&worker.member) && members.contains(&review.member));
    let context = store.member_context(&follow, &review.member.id).unwrap();
    assert!(context.contains(note) && !context.contains("仅制作成员可见"));
    store.begin_chat(follow.clone(), "test".into()).unwrap();
    let mut forged = worker.member.clone();
    forged.permission = PermissionMode::Full;
    assert!(selected_peer(&mut store, &follow, vec![forged]).is_err());
    let mut continued = Vec::new();
    for member in members {
        continued.push(selected_peer(&mut store, &follow, vec![member]).unwrap());
    }
    assert_eq!(store.task_activity(&root.id).unwrap().len(), 3);
    for run in continued {
        let status = if run.member == review.member {
            ChatStatus::Cancelled
        } else {
            ChatStatus::Completed
        };
        store.finish_chat(&run.id, status, "").unwrap();
    }
    store
        .finish_chat(&follow.request_id, ChatStatus::Completed, "")
        .unwrap();
    assert_eq!(
        store.discussion_members(&follow).unwrap().unwrap(),
        vec![worker.member]
    );
}

fn fail_network(store: &mut Store, id: &str) -> ChatRun {
    let error = AppError::new("network_timeout", "连接中断");
    store
        .finish_chat_with_preview(id, ChatStatus::Failed, &error.message, None, Some(&error))
        .unwrap()
}

#[test]
fn accepted_decisions_survive_chatter_and_unsolicited_rewrites_until_actual_objections() {
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let first = store
        .plan_action(root, "propose", None, "点击播放，结尾停留")
        .unwrap();
    store.plan_action(root, "agree", first.id, "").unwrap();
    store
        .team_post(&peer.id, "淡入速度可以联调", None, None)
        .unwrap();
    assert_eq!(
        store
            .plan_action(&peer.id, "propose", first.id, "按下开始，结尾停留")
            .unwrap_err()
            .code,
        "plan_reviewing"
    );
    let same = store
        .plan_action(&peer.id, "propose", first.id, "点击播放，结尾停留")
        .unwrap();
    assert_eq!(same.id, first.id);
    assert!(same.members[0].agreed && !same.members[1].read);
    assert!(store.plan_action(&peer.id, "agree", first.id, "").is_err());
    let posts = store.team_posts(root, 0).unwrap();
    store.team_received(&peer.id, &posts).unwrap();
    store
        .plan_action(&peer.id, "object", first.id, "用户要求无人操作也能看完")
        .unwrap();
    let revised = store
        .plan_action(root, "propose", first.id, "自动播放，点击可重播")
        .unwrap();
    assert_ne!(revised.id, first.id);
    assert!(
        revised
            .members
            .iter()
            .all(|m| !m.agreed && m.objection.is_none())
    );
}

#[test]
fn stalled_review_preserves_latest_plan_and_never_counts_chatter_or_rewrites_as_approval() {
    use std::time::{Duration, Instant};
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let now = Instant::now();
    let mut guard = ReviewGuard::new(now);
    let first = store.plan_action(root, "propose", None, "提案甲").unwrap();
    store.plan_action(root, "agree", first.id, "").unwrap();
    store.plan_action(&peer.id, "read", None, "").unwrap();
    store
        .plan_action(&peer.id, "object", first.id, "要兼顾竖屏")
        .unwrap();
    assert!(!store.pause_stalled_review(root, &mut guard, now).unwrap());
    store.team_post(&peer.id, "换一个说法", None, None).unwrap();
    let other = store
        .plan_action(root, "propose", first.id, "提案乙")
        .unwrap();
    store.plan_action(root, "agree", other.id, "").unwrap();
    assert!(
        !store
            .pause_stalled_review(root, &mut guard, now + Duration::from_secs(299))
            .unwrap()
    );
    assert!(
        store
            .pause_stalled_review(root, &mut guard, now + Duration::from_secs(300))
            .unwrap()
    );
    for id in [root, &peer.id] {
        let r = store
            .finish_chat(id, ChatStatus::Completed, "迟到的回复")
            .unwrap();
        assert_eq!(r.status, ChatStatus::Paused);
        assert!(r.review_pause.as_deref().unwrap().contains("5 分钟"));
        assert!(!r.wake_available());
    }
    assert_eq!(store.active_work_count().unwrap(), 0);
    let plan = store.team_plan(root).unwrap().unwrap();
    assert_eq!(plan.text.as_deref(), Some("提案乙"));
    let task = store.task_runs().unwrap().remove(0);
    assert_eq!(task.status, ChatStatus::Paused);
    assert_eq!(task.errors, 0);
    assert!(!plan.unanimous);
    assert!(confirm(&mut store, &start, other.id.unwrap(), "提案乙").is_err());
    let more = next(&store, &start, "明确后一项要求，继续复核");
    assert!(store.discussion_context(&more).unwrap().contains("提案乙"));
    assert!(store.discussion_members(&more).unwrap().is_some());
}

#[test]
fn paused_before_draft_shares_only_each_members_latest_public_note() {
    use std::time::{Duration, Instant};
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let now = Instant::now();
    let mut guard = ReviewGuard::new(now);
    store.team_post(root, "已放弃的想法", None, None).unwrap();
    store
        .team_post(&peer.id, "保留纵向构图", None, None)
        .unwrap();
    store
        .agent_send(root, &peer.session_id, "仅私下发给你")
        .unwrap();
    store.team_post(root, "用几何片段拼合", None, None).unwrap();
    assert!(!store.pause_stalled_review(root, &mut guard, now).unwrap());
    assert!(
        store
            .pause_stalled_review(root, &mut guard, now + Duration::from_secs(301))
            .unwrap()
    );
    for who in [root, &peer.id] {
        store.finish_chat(who, ChatStatus::Cancelled, "").unwrap();
    }
    let ctx = store
        .discussion_context(&next(&store, &start, "请继续"))
        .unwrap();
    assert!(ctx.contains("保留纵向构图") && ctx.contains("用几何片段拼合"));
    assert!(ctx.contains("未定稿的公开意见 · 审阅者"));
    assert!(!ctx.contains("已放弃的想法") && !ctx.contains("仅私下发给你"));
}

#[test]
fn peer_can_recover_during_grace_and_exhaustion_stops_only_this_review() {
    use std::time::{Duration, Instant};
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let now = Instant::now();
    let mut guard = ReviewGuard::new(now);
    let revision = store.snapshot().unwrap().revision;
    for attempt in 1..=5 {
        let failed = fail_network(&mut store, &peer.id);
        let at = now + Duration::from_secs(attempt * 10);
        assert!(!store.pause_stalled_review(root, &mut guard, at).unwrap());
        let awake = store.wake_agent(root, &failed, revision).unwrap().run;
        assert_eq!(awake.wake_count, Some(attempt as u8));
        assert!(
            !store
                .pause_stalled_review(root, &mut guard, at + Duration::from_secs(1))
                .unwrap()
        );
    }
    fail_network(&mut store, &peer.id);
    assert!(
        store
            .pause_stalled_review(root, &mut guard, now + Duration::from_secs(61))
            .unwrap()
    );
    let stopped = store
        .finish_chat(root, ChatStatus::Cancelled, "已停止")
        .unwrap();
    assert_eq!(stopped.status, ChatStatus::Paused);
    assert!(stopped.message.contains("审阅者 已用完 5 次唤醒"));
    assert_eq!(store.active_work_count().unwrap(), 0);
}

#[test]
fn a_slow_exit_after_unanimous_consent_preserves_the_one_click_production_option() {
    use std::time::{Duration, Instant};
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let goal = "点击播放，循环结束时停留";
    let version = store
        .plan_action(root, "propose", None, goal)
        .unwrap()
        .id
        .unwrap();
    store.plan_action(&peer.id, "read", None, "").unwrap();
    for id in [root, &peer.id] {
        store.plan_action(id, "agree", Some(version), "").unwrap();
    }
    store
        .finish_chat(root, ChatStatus::Completed, "已确认")
        .unwrap();
    let now = Instant::now();
    let mut guard = ReviewGuard::new(now);
    assert!(!store.pause_stalled_review(root, &mut guard, now).unwrap());
    assert!(
        !store
            .pause_stalled_review(root, &mut guard, now + Duration::from_secs(89))
            .unwrap()
    );
    assert!(
        store
            .pause_stalled_review(root, &mut guard, now + Duration::from_secs(90))
            .unwrap()
    );
    assert_eq!(
        confirm(&mut store, &start, version, goal).unwrap_err().code,
        "chat_busy"
    );
    let exited = store
        .finish_chat(&peer.id, ChatStatus::Cancelled, "")
        .unwrap();
    assert_eq!(exited.status, ChatStatus::Paused);
    assert!(store.team_plan(root).unwrap().unwrap().unanimous);
    assert_eq!(store.snapshot().unwrap().tasks.len(), 1);
    assert_eq!(
        confirm(&mut store, &start, version, goal).unwrap().tasks[1].goal,
        goal
    );
}

#[test]
fn recovering_one_reviewer_does_not_restart_the_other_reviewers_deadline() {
    use std::time::{Duration, Instant};
    let (dir, mut store) = db();
    let (start, first) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let author = store.chat_run(root).unwrap().unwrap();
    let second = super::peers::peer(&mut store, &author, "动画", PermissionMode::ReadOnly).unwrap();
    let now = Instant::now();
    let mut guard = ReviewGuard::new(now);
    let mut tick = |s: &mut Store, t| {
        s.pause_stalled_review(root, &mut guard, now + Duration::from_secs(t))
            .unwrap()
    };
    let failed = fail_network(&mut store, &first.id);
    assert!(!tick(&mut store, 0));
    fail_network(&mut store, &second.id);
    assert!(!tick(&mut store, 10));
    let rev = store.snapshot().unwrap().revision;
    store.wake_agent(root, &failed, rev).unwrap();
    assert!(!tick(&mut store, 89));
    store
        .discussion_feedback(root, root, &id(), "补充播放方式")
        .unwrap();
    assert!(!tick(&mut store, 99));
    assert!(tick(&mut store, 100));
    let cause = store.chat_run(root).unwrap().unwrap().review_pause.unwrap();
    assert!(cause.contains("动画运行中断") && !cause.contains("审阅者"));
}

#[test]
fn early_departure_times_out_but_a_manual_stop_and_an_objection_are_not_departures() {
    use std::time::{Duration, Instant};
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let now = Instant::now();
    let mut guard = ReviewGuard::new(now);
    let plan = store.plan_action(root, "propose", None, "第一版").unwrap();
    store.plan_action(&peer.id, "read", None, "").unwrap();
    store
        .plan_action(&peer.id, "object", plan.id, "需要竖屏")
        .unwrap();
    store
        .finish_chat(&peer.id, ChatStatus::Completed, "给出异议")
        .unwrap();
    for t in [0, 100] {
        assert!(
            !store
                .pause_stalled_review(root, &mut guard, now + Duration::from_secs(t))
                .unwrap()
        );
    }
    store
        .plan_action(root, "propose", plan.id, "增加竖屏")
        .unwrap();
    for t in [110, 199] {
        assert!(
            !store
                .pause_stalled_review(root, &mut guard, now + Duration::from_secs(t))
                .unwrap()
        );
    }
    assert!(
        store
            .pause_stalled_review(root, &mut guard, now + Duration::from_secs(200))
            .unwrap()
    );
    assert!(
        store
            .chat_run(root)
            .unwrap()
            .unwrap()
            .message
            .contains("90 秒")
    );
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    store.cancel_chat(root).unwrap();
    store.cancel_chat(&peer.id).unwrap();
    assert!(
        !store
            .pause_stalled_review(root, &mut guard, now + Duration::from_secs(900))
            .unwrap()
    );
    let stopped = store.finish_chat(root, ChatStatus::Completed, "").unwrap();
    assert_eq!(stopped.status, ChatStatus::Cancelled);
    assert!(stopped.review_pause.is_none());
}

#[test]
fn fresh_feedback_and_new_contributors_reads_and_positions_allow_useful_discussion_beyond_twelve_minutes()
 {
    use std::time::{Duration, Instant};
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let now = Instant::now();
    let mut guard = ReviewGuard::new(now);
    let mut tick = |s: &mut Store, t| {
        s.pause_stalled_review(root, &mut guard, now + Duration::from_secs(t))
            .unwrap()
    };
    assert!(!tick(&mut store, 0));
    store
        .discussion_feedback(root, root, &id(), "改成无缝循环")
        .unwrap();
    assert!(!tick(&mut store, 299));
    assert!(!tick(&mut store, 305));
    let id = store.team_plan(root).unwrap().unwrap().id;
    let plan = store
        .plan_action(&peer.id, "propose", id, "无缝循环")
        .unwrap();
    assert!(!tick(&mut store, 570));
    store.plan_action(&peer.id, "agree", plan.id, "").unwrap();
    assert!(!tick(&mut store, 850));
    assert!(!tick(&mut store, 1019));
    store.plan_action(root, "read", None, "").unwrap();
    assert!(!tick(&mut store, 1100));
    store
        .plan_action(root, "object", plan.id, "交界处不能黑屏")
        .unwrap();
    assert!(!tick(&mut store, 1395));
    store
        .plan_action(root, "object", plan.id, "交界处避免黑屏")
        .unwrap();
    assert!(!tick(&mut store, 1694));
    assert!(tick(&mut store, 1695));
    assert!(
        store
            .chat_run(root)
            .unwrap()
            .unwrap()
            .message
            .contains("未能解决分歧")
    );
}

#[test]
fn initial_contributions_count_once_but_repeated_chatter_never_keeps_the_team_running() {
    use std::time::{Duration, Instant};
    let (dir, mut store) = db();
    let (start, peer) = discussion_pair(&mut store, dir.path());
    let root = &start.request_id;
    let now = Instant::now();
    let mut guard = ReviewGuard::new(now);
    let mut tick = |s: &mut Store, t| {
        s.pause_stalled_review(root, &mut guard, now + Duration::from_secs(t))
            .unwrap()
    };
    store.team_post(root, "横屏全景", None, None).unwrap();
    assert!(!tick(&mut store, 10));
    store
        .team_post(&peer.id, "竖屏采用特写", None, None)
        .unwrap();
    assert!(!tick(&mut store, 290));
    assert!(!tick(&mut store, 311));
    for t in [430, 520, 589] {
        store.team_post(&peer.id, "同意用特写", None, None).unwrap();
        assert!(!tick(&mut store, t));
    }
    assert!(tick(&mut store, 590));
    assert!(
        store
            .chat_run(root)
            .unwrap()
            .unwrap()
            .message
            .contains("执行方案")
    );
}

#[test]
fn watchdog_and_failed_tools_can_resume_but_a_user_stop_takes_precedence() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    let rev = store.snapshot().unwrap().revision;
    let fail = |store: &mut Store, id: &str, code: &str, preview: Option<&str>| {
        let err = AppError::new(code, "工具或模型没有继续输出");
        store
            .finish_chat_with_preview(id, ChatStatus::Failed, &err.message, preview, Some(&err))
            .unwrap()
    };
    let preview = "已核对第一处变更";
    let timeout = fail(&mut store, &worker.id, "run_timeout", Some(preview));
    assert_eq!(timeout.status, ChatStatus::Interrupted);
    let page = store.chat_page(&worker.session_id, None).unwrap();
    let partial = page.entries.last().unwrap();
    assert_eq!(partial.text, preview);
    assert!(
        store
            .agent_target(&root.id, "制作")
            .unwrap()
            .wake_available()
    );
    let resumed = store.wake_agent(&root.id, &timeout, rev).unwrap().run;
    assert_eq!(resumed.id, worker.id);
    assert_eq!(resumed.wake_count, Some(1));
    assert_eq!(resumed.member, worker.member);
    store.cancel_chat(&worker.id).unwrap();
    assert!(store.wake_target(&root.id, "制作").is_err());
    let cancelled = fail(
        &mut store,
        &worker.id,
        "run_timeout",
        Some("已核对第二处变更"),
    );
    assert_eq!(cancelled.status, ChatStatus::Cancelled);
    assert!(!cancelled.wake_available());
    let page = store.chat_page(&worker.session_id, None).unwrap();
    assert_eq!(page.entries.last().unwrap().text, "已核对第二处变更");
    let local = fail(&mut store, &review.id, "tool_failed", None);
    assert_eq!(local.status, ChatStatus::Failed);
    assert!(local.wake_available());
    assert_eq!(
        store.wake_agent(&root.id, &local, rev).unwrap().run.id,
        review.id
    );
}

#[test]
fn any_abnormal_exit_shares_the_same_wake_budget_without_an_error_code_allowlist() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    let rev = store.snapshot().unwrap().revision;
    for (i, code) in ["client_exit", "route_length", "tool_failed", "unknown", ""]
        .into_iter()
        .enumerate()
    {
        let error = AppError::new(code, "保留这次中断的原因");
        let failed = store
            .finish_chat_with_preview(
                &worker.id,
                ChatStatus::Failed,
                &error.message,
                Some("保留中断前的内容"),
                (!code.is_empty()).then_some(&error),
            )
            .unwrap();
        let sender = if i % 2 == 0 { &review } else { &root };
        let target = store.wake_target(&sender.id, "制作").unwrap();
        assert_eq!(target.message, error.message);
        assert_eq!(target.id, failed.id);
        let resumed = store.wake_agent(&sender.id, &target, rev).unwrap().run;
        assert_eq!(resumed.wake_count, Some(i as u8 + 1));
        assert_eq!(resumed.session_id, worker.session_id);
        assert_eq!(resumed.member, worker.member);
        assert!(!resumed.wake_available());
    }
    let stopped = store
        .finish_chat(&worker.id, ChatStatus::Interrupted, "退出")
        .unwrap();
    assert!(!stopped.wake_available());
    for sender in [&root, &review] {
        assert_eq!(
            store.wake_target(&sender.id, "制作").unwrap_err().code,
            "wake_limit"
        );
    }
}

#[test]
fn truncated_model_output_can_be_resumed_by_a_peer_without_replaying_the_request() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    let rev = store.snapshot().unwrap().revision;
    let error = AppError::new("route_length", "上游截断，工具未执行");
    assert!(!error.model_connection_failed());
    let interrupt = |store: &mut Store| {
        store
            .finish_chat_with_preview(
                &worker.id,
                ChatStatus::Failed,
                &error.message,
                Some("已确认接口"),
                Some(&error),
            )
            .unwrap()
    };
    let interrupted = interrupt(&mut store);
    assert_eq!(interrupted.status, ChatStatus::Interrupted);
    assert_eq!(interrupted.message, error.message);
    assert!(interrupted.wake_available());
    assert_eq!(interrupted.wake_count, None);
    let resumed = store.wake_agent(&review.id, &interrupted, rev).unwrap().run;
    assert_eq!(resumed.id, worker.id);
    assert_eq!(resumed.member, worker.member);
    assert_eq!(resumed.wake_count, Some(1));
    assert!(store.wake_agent(&root.id, &interrupted, rev).is_err());
    store.cancel_chat(&worker.id).unwrap();
    let stopped = interrupt(&mut store);
    assert_eq!(stopped.status, ChatStatus::Cancelled);
    assert!(!stopped.wake_available());
}

#[test]
fn explicit_wake_shares_five_attempts_across_peers_and_retains_inbox_and_role() {
    let (dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    let rev = store.snapshot().unwrap().revision;
    store
        .agent_send(&root.id, &worker.session_id, "核对现有文件")
        .unwrap();
    store.append_chat(&worker.id, "正在检查").unwrap();
    let mut failed = fail_network(&mut store, &worker.id);
    let rejected = store
        .agent_send(&review.id, "制作", "普通消息不能唤醒")
        .unwrap_err();
    assert!(rejected.message.contains("canWake=true"));
    assert!(
        store
            .agent_target(&root.id, "制作")
            .unwrap()
            .wake_available()
    );
    for n in 1..=5 {
        let actor = if n % 2 == 0 { &root } else { &review };
        let old = failed.clone();
        let active = store.wake_agent(&actor.id, &failed, rev).unwrap().run;
        assert_eq!(active.status, ChatStatus::Running);
        assert_eq!(active.id, worker.id);
        assert_eq!(active.member, worker.member);
        assert_eq!(active.wake_count, Some(n));
        assert_eq!(
            store.agent_inbox(&active.id, 0).unwrap()[0].body,
            "核对现有文件"
        );
        assert!(store.wake_agent(&root.id, &old, rev).is_err());
        assert_eq!(store.task_runs().unwrap()[0].agents, 3);
        failed = fail_network(&mut store, &worker.id);
        assert!(store.wake_agent(&review.id, &old, rev).is_err());
    }
    drop(store);
    let mut store = Store::open(&dir.path().join("chat.db")).unwrap();
    assert_eq!(
        store.wake_agent(&review.id, &failed, rev).unwrap_err().code,
        "wake_limit"
    );
    assert!(
        !store
            .agent_target(&review.id, "制作")
            .unwrap()
            .wake_available()
    );
    assert_eq!(
        store
            .agent_flow(&root.id, None, None)
            .unwrap()
            .signals
            .iter()
            .filter(|s| s.kind == AgentSignalKind::Wake)
            .count(),
        5
    );
    assert!(
        store
            .chat_context(&worker.session_id)
            .unwrap()
            .contains("正在检查")
    );
    assert!(store.agent_output(&review.id, "制作").unwrap().1.is_none());
}

#[test]
fn single_read_waits_for_output_or_inbox_and_receipts_only_finished_work() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    store.append_chat(&worker.id, "处理中").unwrap();
    let poll = store
        .read_agent(&review.id, "制作", Some(0), false)
        .unwrap();
    assert!(poll.pending && poll.output.is_none());
    let elapsed = store.read_agent(&review.id, "制作", Some(0), true).unwrap();
    assert!(!elapsed.pending && !elapsed.can_fix);
    assert_eq!(elapsed.output.as_deref(), Some("处理中"));
    let seq = u32::try_from(store.agent_send(&root.id, "审核", "确认进度").unwrap()).unwrap();
    let mail = store
        .read_agent(&review.id, "制作", Some(0), false)
        .unwrap();
    assert!(!mail.pending && !mail.can_fix);
    assert_eq!(mail.inbox[0].sequence, seq);
    assert!(
        store
            .read_agent(&review.id, "制作", Some(seq), false)
            .unwrap()
            .pending
    );
    let result_count = |s: &Store| {
        s.agent_flow(&root.id, None, None)
            .unwrap()
            .signals
            .into_iter()
            .filter(|e| e.kind == AgentSignalKind::Result)
            .count()
    };
    assert_eq!(result_count(&store), 0);
    store
        .finish_chat(&worker.id, ChatStatus::Completed, "")
        .unwrap();
    for agent in ["制作", worker.session_id.as_str()] {
        let read = store.read_agent(&review.id, agent, None, false).unwrap();
        assert!(read.can_fix && !read.can_rejoin && !read.pending);
        assert_eq!(read.output.as_deref(), Some("处理中"));
        assert!(read.inbox.is_empty());
    }
    assert_eq!(result_count(&store), 1);
    let done = store.chat_run(&worker.id).unwrap().unwrap();
    store
        .wake_agent_for(
            &review.id,
            &done,
            store.snapshot().unwrap().revision,
            Some("核对结果"),
        )
        .unwrap();
    let again = store.read_agent(&review.id, "制作", None, false).unwrap();
    assert!(again.output.is_none() && !again.can_fix);
}

#[test]
fn legacy_review_pause_matches_the_roster_and_does_not_retry_forever() {
    let (dir, mut store) = db();
    let (root, worker, reviewer) = wake_team(&mut store);
    let legacy = rusqlite::Connection::open(dir.path().join("chat.db")).unwrap();
    legacy
        .execute(
            "UPDATE chat_runs SET status='failed',payload=json_set(payload,'$.status','failed',
         '$.reviewPause','讨论暂停') WHERE id=?1",
            [&worker.id],
        )
        .unwrap();
    let roster = store.team_presence(&root.id).unwrap();
    let member = roster.iter().find(|r| r.run_id == worker.id).unwrap();
    assert_eq!(member.status, ChatStatus::Paused);
    assert_eq!(
        store
            .collect_deliveries(&reviewer.id, &[member], |run, answer, fix| {
                (run.status.clone(), answer, fix)
            })
            .unwrap()
            .unwrap(),
        [(ChatStatus::Paused, None, false)]
    );
}

#[test]
fn roster_uses_instance_ids_before_names_and_rejects_ambiguous_names() {
    let member = |run: &str, agent: &str, name: &str| TeamPresence {
        run_id: run.to_owned(),
        agent: agent.to_owned(),
        name: name.to_owned(),
        status: ChatStatus::Running,
    };
    let roster = [
        member("first", "A", "制作"),
        member("other", "B", "A"),
        member("second", "A", "制作"),
        member("last", "C", "审核"),
    ];
    let index = TeamPresence::by_identity(&roster);
    assert!(index["制作"].is_none());
    assert_eq!(index["A"].unwrap().run_id, "first");
    assert_eq!(index["审核"].unwrap().agent, "C");
}

#[test]
fn batch_delivery_rolls_back_receipts_on_changed_members_and_excludes_private_runs() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    store.append_chat(&worker.id, "已交付").unwrap();
    store
        .finish_chat(&worker.id, ChatStatus::Completed, "")
        .unwrap();
    let team = store.team_presence(&root.id).unwrap();
    let item = team.iter().find(|m| m.run_id == worker.id).unwrap();
    let stale = TeamPresence {
        run_id: root.id.clone(),
        agent: root.session_id.clone(),
        name: root.member.name.clone(),
        status: ChatStatus::Completed,
    };
    let read = |members: &[&TeamPresence]| {
        store.collect_deliveries(&review.id, members, |_, body, can_fix| (body, can_fix))
    };
    assert!(read(&[item, &stale]).unwrap().is_none());
    assert!(
        store
            .wake_target_for(&review.id, "制作", Some("修复"))
            .is_err()
    );
    let foreign = TeamPresence {
        agent: "无关会话".into(),
        ..stale
    };
    assert!(read(&[item, &foreign]).is_err());
    assert!(
        store
            .wake_target_for(&review.id, "制作", Some("修复"))
            .is_err()
    );
    for _ in 0..2 {
        assert_eq!(
            read(&[item]).unwrap().unwrap(),
            [(Some("已交付".to_string()), true)]
        );
    }
    assert_eq!(
        store
            .agent_flow(&root.id, None, None)
            .unwrap()
            .signals
            .iter()
            .filter(|e| e.kind == AgentSignalKind::Result)
            .count(),
        1
    );
}

#[test]
fn rework_requires_a_fresh_receipt_and_never_reuses_an_old_delivery() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    let rev = store.snapshot().unwrap().revision;
    let report = "横屏打开后字幕遮挡，预期保持两行";
    let issue = Some(report);
    store.append_chat(&worker.id, "首版已交付").unwrap();
    let original = store
        .finish_chat(&worker.id, ChatStatus::Completed, "")
        .unwrap();
    for error in [
        store.agent_send(&review.id, "制作", "请修复").unwrap_err(),
        store
            .team_post(&review.id, "请修复", None, Some("制作"))
            .unwrap_err(),
    ] {
        assert_eq!(error.code, "agent_unavailable");
        assert!(error.message.contains("agent_read"));
        assert!(error.message.contains("canFix=true"));
    }
    assert!(store.agent_inbox(&review.id, 0).unwrap().is_empty());
    assert!(store.wake_target_for(&review.id, "制作", issue).is_err());
    for _ in 0..2 {
        store.agent_result_read(&review.id, &worker.id).unwrap();
    }
    assert_eq!(
        store
            .agent_flow(&root.id, None, None)
            .unwrap()
            .signals
            .iter()
            .filter(|s| s.kind == AgentSignalKind::Result)
            .count(),
        1
    );
    assert!(store.can_request_fix(&review.id, &original).unwrap());
    assert!(!store.can_request_fix(&root.id, &original).unwrap());
    assert!(
        store
            .wake_target_for(&review.id, "制作", Some("   "))
            .is_err()
    );
    assert!(store.wake_target_for(&review.id, "制作", None).is_err());
    let authorized = store.wake_target_for(&review.id, "制作", issue).unwrap();
    let fixed = store
        .wake_agent_for(&review.id, &authorized, rev, issue)
        .unwrap()
        .run;
    assert_eq!(fixed.member, worker.member);
    assert_eq!(fixed.wake_count, Some(1));
    assert!(
        store
            .wake_agent_for(&review.id, &authorized, rev, issue)
            .is_err()
    );
    assert_eq!(store.agent_inbox(&worker.id, 0).unwrap()[0].body, report);
    assert!(
        store
            .chat_context(&worker.session_id)
            .unwrap()
            .contains("首版已交付")
    );
    assert!(store.agent_output(&review.id, "制作").unwrap().1.is_none());
    store.append_chat(&worker.id, "已复测横屏").unwrap();
    let second = store
        .finish_chat(&worker.id, ChatStatus::Completed, "")
        .unwrap();
    assert!(!store.can_request_fix(&review.id, &second).unwrap());
    assert_eq!(
        store.agent_output(&review.id, "制作").unwrap().1.as_deref(),
        Some("已复测横屏")
    );
    store.agent_result_read(&review.id, &worker.id).unwrap();
    store.agent_result_read(&root.id, &worker.id).unwrap();
    assert!(
        store
            .wake_agent_for(&review.id, &authorized, rev, issue)
            .is_err()
    );
    store.wake_agent_for(&root.id, &second, rev, issue).unwrap();
    store
        .finish_chat(&worker.id, ChatStatus::Completed, "")
        .unwrap();
    assert!(store.agent_output(&review.id, "制作").unwrap().1.is_none());
    assert!(store.agent_result_read(&review.id, &worker.id).is_err());
    assert!(store.wake_target_for(&review.id, "制作", issue).is_err());
}

#[test]
fn hosted_roster_keeps_workers_intact_and_counts_the_extra_seat() {
    let (_dir, mut store) = db();
    let mut session = input().session;
    session.members[0].prompt = "只做字体排版".into();
    let owner = &session.members[0];
    let other_members = (1..=9)
        .map(|n| Member {
            id: id(),
            name: format!("设计 {n}"),
            ..owner.clone()
        })
        .collect::<Vec<_>>();
    let mut task = WorkTask {
        session_id: session.id.clone(),
        host_id: Some(id()),
        source: None,
        mode: TaskMode::Create,
        goal: "统一交付".into(),
        team_name: None,
        start_members: std::iter::once(owner)
            .chain(&other_members)
            .map(|m| m.id.clone())
            .collect(),
        collaborators: other_members,
        preset: Default::default(),
        prompts: Default::default(),
    };
    let save = |store: &mut Store, task: &WorkTask| {
        change(
            store,
            Command::SaveTask {
                session: session.clone(),
                task: task.clone(),
            },
        )
    };
    assert_eq!(save(&mut store, &task).unwrap_err().code, "swarm_required");
    task.mode = TaskMode::Swarm;
    let full = save(&mut store, &task).unwrap();
    assert_eq!(full.tasks[0].start_members.len(), 11);
    assert_eq!(full.tasks[0].start_members.first(), task.host_id.as_ref());
    assert_eq!(full.sessions[0].members[0].model, owner.model);
    assert_eq!(full.sessions[0].members[0].prompt, "");
    assert_eq!(full.tasks[0].collaborators[0], *owner);
    let again = change(
        &mut store,
        Command::SaveTask {
            session: full.sessions[0].clone(),
            task: full.tasks[0].clone(),
        },
    )
    .unwrap();
    assert_eq!(again.tasks[0], full.tasks[0]);
    task.start_members.pop();
    task.mode = TaskMode::Create;
    let nine = save(&mut store, &task).unwrap();
    assert_eq!(nine.tasks[0].start_members.len(), 10);
    let limited = change(&mut store, Command::SetMaxConcurrentRuns { limit: 9 }).unwrap();
    assert_eq!(
        store
            .task_input(&task.session_id, limited.revision)
            .unwrap_err()
            .code,
        "busy"
    );
    task.host_id = None;
    let free = save(&mut store, &task).unwrap();
    assert_eq!(
        store
            .task_input(&task.session_id, free.revision)
            .unwrap()
            .1
            .len(),
        8
    );
    task.host_id = Some(id());
    task.mode = TaskMode::Single;
    task.start_members.truncate(1);
    assert_eq!(save(&mut store, &task).unwrap_err().code, "invalid_host");
    let mut json = serde_json::to_value(task).unwrap();
    json.as_object_mut().unwrap().remove("hostId");
    assert_eq!(
        serde_json::from_value::<WorkTask>(json).unwrap().host_id,
        None
    );
}

#[test]
fn wake_respects_user_stop_completed_members_and_unrelated_tasks() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    let other = store
        .begin_chat(current(&store, input()), "cli".into())
        .unwrap()
        .run;
    let rev = store.snapshot().unwrap().revision;
    let failed = fail_network(&mut store, &root.id);
    assert!(store.wake_agent(&other.id, &failed, rev).is_err());
    let resumed = store.wake_agent(&review.id, &failed, rev).unwrap();
    assert_eq!(resumed.run.id, root.id);
    store.cancel_chat(&root.id).unwrap();
    let cancelled = fail_network(&mut store, &root.id);
    assert_eq!(cancelled.status, ChatStatus::Cancelled);
    assert!(store.wake_agent(&review.id, &cancelled, rev).is_err());
    let completed = store
        .finish_chat(&worker.id, ChatStatus::Completed, "已完成")
        .unwrap();
    assert!(store.wake_agent(&review.id, &completed, rev).is_err());
    assert!(store.wake_target(&review.id, "审核").is_err());
}

#[test]
fn stale_wake_is_rejected_after_caller_stops_or_user_starts_a_new_turn() {
    let (_dir, mut store) = db();
    let (root, worker, review) = wake_team(&mut store);
    let failed = fail_network(&mut store, &root.id);
    let rev = store.snapshot().unwrap().revision;
    store.cancel_chat(&worker.id).unwrap();
    assert!(store.wake_agent(&worker.id, &failed, rev).is_err());
    let mut follow = current(&store, input());
    follow.session = store.snapshot().unwrap().sessions[0].clone();
    assert_eq!(
        store
            .begin_chat(follow.clone(), "cli".into())
            .unwrap_err()
            .code,
        "chat_busy"
    );
    store
        .finish_chat(&worker.id, ChatStatus::Cancelled, "")
        .unwrap();
    store
        .finish_chat(&review.id, ChatStatus::Completed, "")
        .unwrap();
    let private = store.begin_chat(follow, "cli".into()).unwrap().run;
    store
        .finish_chat(&private.id, ChatStatus::Completed, "另一次对话")
        .unwrap();
    let rev = store.snapshot().unwrap().revision;
    assert!(store.wake_agent(&review.id, &failed, rev).is_err());
}

#[test]
fn activity_pages_keep_public_details_local_and_ignore_late_events() {
    let (_dir, mut store) = db();
    let run = store.begin_chat(input(), "cli".into()).unwrap().run;
    store.record_tool_step(&run.id, "旧版工具摘要").unwrap();
    store.record_public_summary(&run.id, "公开说明").unwrap();
    let mut step = ToolActivity {
        call: id(),
        phase: StepPhase::Completed,
        label: "执行本地命令".into(),
        input: "读取样例.txt".into(),
        output: "仅本机可见的结果".into(),
    };
    for i in 0..63 {
        step.call = i.to_string();
        assert!(store.chat_activity(&run.id, &step).unwrap());
    }
    let first = store.run_activity(&run.id, 0).unwrap();
    assert_eq!(first.len(), 64);
    assert_eq!(first[0].step.phase, StepPhase::Note);
    assert_eq!(first[0].step.label, "旧版工具摘要");
    assert!(first[0].step.output.is_empty());
    assert_eq!(first[1].step.output, "公开说明");
    let cursor = first.last().unwrap().sequence;
    store
        .finish_chat(&run.id, ChatStatus::Completed, "")
        .unwrap();
    assert!(!store.chat_activity(&run.id, &step).unwrap());
    let last = store.run_activity(&run.id, cursor).unwrap();
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].step.call, "62");
    assert_eq!(last[0].step.output, step.output);
    assert!(
        store
            .run_activity(&run.id, last[0].sequence)
            .unwrap()
            .is_empty()
    );
    let inspection = store
        .member_inspection(&run.session_id, &run.member.id, Some(&run.id))
        .unwrap();
    assert_eq!(
        inspection
            .trace
            .iter()
            .filter(|t| t.detail == step.label)
            .count(),
        63
    );
    assert!(
        inspection
            .trace
            .iter()
            .all(|t| { !t.detail.contains(&step.input) && !t.detail.contains(&step.output) })
    );
}

#[test]
fn task_modes_survive_save_and_discussion_cannot_be_promoted_by_a_later_turn() {
    for mode in TaskMode::ALL {
        let (_dir, mut store) = db();
        let session = input().session;
        let id = session.id.clone();
        let task = WorkTask {
            host_id: None,
            source: None,
            preset: Default::default(),
            prompts: Default::default(),
            start_members: vec![session.members[0].id.clone()],
            session_id: id.clone(),
            mode,

            goal: "我的原始目标".into(),
            team_name: None,
            collaborators: if mode == TaskMode::Single {
                vec![]
            } else {
                input().session.members
            },
        };
        let state = change(
            &mut store,
            Command::SaveTask {
                session: session.clone(),
                task,
            },
        )
        .unwrap();
        let (start, others, stored) = store.task_input(&id, state.revision).unwrap();
        assert_eq!(mode, stored);
        assert!(others.is_empty());
        for member in start.session.members.iter().chain(&others) {
            assert_eq!(
                member.permission == PermissionMode::ReadOnly,
                mode.read_only()
            );
        }
        let root = store
            .start_run(
                start.clone(),
                "cli".into(),
                None,
                RunOrigin::Task { epoch: None },
            )
            .unwrap()
            .run;
        if mode == TaskMode::Single {
            assert_eq!(
                super::peers::peer(&mut store, &root, "协作", PermissionMode::ReadOnly)
                    .unwrap_err()
                    .code,
                "single_agent"
            );
        }
        store.finish_chat(&id, ChatStatus::Completed, "").unwrap();
        let mut again = next(&store, &start, "继续");
        if mode.read_only() {
            assert_eq!(
                change(&mut store, Command::SaveSession { session })
                    .unwrap_err()
                    .code,
                "discussion_read_only"
            );
            again.session.members[0].permission = PermissionMode::Workspace;
            assert_eq!(
                store
                    .begin_chat(again.clone(), "cli".into())
                    .unwrap_err()
                    .code,
                "discussion_read_only"
            );
            again.session.members[0].permission = PermissionMode::ReadOnly;
        }
        let follow = store.begin_chat(again, "cli".into()).unwrap().run;
        if mode == TaskMode::Single {
            assert_eq!(
                super::peers::peer(&mut store, &follow, "协作", PermissionMode::ReadOnly)
                    .unwrap_err()
                    .code,
                "single_agent"
            );
        }
    }
}

#[test]
fn single_cannot_start_more_than_one_member() {
    let (_dir, mut store) = db();
    let session = input().session;
    let collaborators = input().session.members;
    let task = WorkTask {
        host_id: None,
        source: None,
        preset: Default::default(),
        prompts: Default::default(),
        start_members: vec![session.members[0].id.clone(), collaborators[0].id.clone()],
        session_id: session.id.clone(),
        mode: TaskMode::Single,

        goal: "自己完成".into(),
        team_name: None,
        collaborators,
    };
    assert_eq!(
        change(&mut store, Command::SaveTask { session, task })
            .unwrap_err()
            .code,
        "single_agent"
    );
    assert!(store.snapshot().unwrap().tasks.is_empty());
}

#[test]
fn explicit_roster_is_frozen_and_initial_start_is_idempotent() {
    let (dir, mut store) = db();
    let request = input();
    let session = request.session;
    let id = session.id.clone();
    let mut assistant = input().session.members.remove(0);
    assistant.name = "审阅".into();
    assistant.prompt = "核对事实".into();
    let mut team = Team {
        preset: Default::default(),
        project_id: String::new(),
        id: super::id(),
        name: "编辑组".into(),
        members: vec![session.members[0].clone(), assistant.clone()],
    };
    change(&mut store, Command::SaveTeam { team: team.clone() }).unwrap();
    let task = WorkTask {
        host_id: None,
        source: None,
        preset: Default::default(),
        prompts: Default::default(),
        start_members: vec![session.members[0].id.clone(), assistant.id.clone()],
        session_id: id.clone(),
        mode: TaskMode::Create,

        goal: "核对交付内容".into(),
        team_name: Some(team.name.clone()),
        collaborators: vec![assistant.clone()],
    };
    change(
        &mut store,
        Command::SaveTask {
            session: session.clone(),
            task: task.clone(),
        },
    )
    .unwrap();
    team.members[1].prompt = "检查代码".into();
    change(&mut store, Command::SaveTeam { team: team.clone() }).unwrap();
    change(&mut store, Command::DeleteTeam { team_id: team.id }).unwrap();
    drop(store);
    let mut store = Store::open(&dir.path().join("chat.db")).unwrap();
    let state = store.snapshot().unwrap();
    assert_eq!(state.tasks[0].collaborators[0].prompt, "核对事实");
    assert!(state.teams.is_empty() && store.task_runs().unwrap().is_empty());
    assert!(store.task_input(&id, 0).is_err());
    let (start, roster, mode) = store.task_input(&id, state.revision).unwrap();
    assert_eq!(mode, TaskMode::Create);
    assert_eq!(roster, vec![assistant.clone()]);
    assert!(store.begin_chat(start.clone(), "test".into()).is_err());
    let origin = RunOrigin::Task { epoch: None };
    let root = store
        .start_run(start.clone(), "test".into(), None, origin)
        .unwrap();
    assert!(root.created);
    assert!(
        !store
            .start_run(start, "test".into(), None, origin)
            .unwrap()
            .created
    );
    let mut child = current(&store, input());
    child.text = task.goal.clone();
    child.session.members = vec![assistant];
    let peer = store
        .start_run(
            child,
            "test".into(),
            None,
            RunOrigin::Selected {
                task: &id,
                round: &id,
                epoch: None,
            },
        )
        .unwrap();
    assert!(peer.run.peer.unwrap().parent_run.is_none());
    assert!(
        store
            .agent_flow(&id, None, None)
            .unwrap()
            .signals
            .is_empty()
    );
    assert_eq!(store.task_runs().unwrap()[0].agents, 2);
    assert!(change(&mut store, Command::SaveTask { session, task }).is_err());
    store.stop_work_for_exit().unwrap();
    assert_eq!(store.task_runs().unwrap()[0].status, ChatStatus::Cancelled);
    change(
        &mut store,
        Command::DeleteSession {
            session_id: id.clone(),
            confirmed_sessions: vec![id.clone()],
        },
    )
    .unwrap();
    assert!(store.snapshot().unwrap().tasks.is_empty());
    assert!(
        store
            .agent_flow(&id, None, None)
            .unwrap()
            .signals
            .is_empty()
    );
}

#[test]
fn pending_task_checks_all_members_and_available_capacity() {
    let (_dir, mut store) = db();
    let mut request = input();
    let mut task = WorkTask {
        host_id: None,
        source: None,
        preset: Default::default(),
        prompts: Default::default(),
        start_members: vec![],
        session_id: request.session.id.clone(),
        mode: TaskMode::Swarm,

        goal: "核查".into(),
        team_name: None,
        collaborators: request.session.members.clone(),
    };
    let save = |store: &mut Store, task: &WorkTask, session: &Session| {
        change(
            store,
            Command::SaveTask {
                task: task.clone(),
                session: session.clone(),
            },
        )
    };
    assert_eq!(
        save(&mut store, &task, &request.session).unwrap_err().code,
        "duplicate_member"
    );
    task.collaborators[0].id = id();
    request.session.members[0].permission = PermissionMode::ReadOnly;
    task.start_members = vec![
        request.session.members[0].id.clone(),
        task.collaborators[0].id.clone(),
    ];
    save(&mut store, &task, &request.session).unwrap();
    let state = change(&mut store, Command::SetMaxConcurrentRuns { limit: 1 }).unwrap();
    assert_eq!(
        store
            .task_input(&task.session_id, state.revision)
            .unwrap_err()
            .code,
        "busy"
    );
    assert_eq!(store.active_work_count().unwrap(), 0);
    assert!(store.task_runs().unwrap().is_empty());
}
