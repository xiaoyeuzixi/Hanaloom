use super::*;
use hanaloom_core::git_work::workspace::{EditCapture, WorkspaceQuery, WorkspaceResult};

fn request(store: &Store, start: &ChatStart) -> ChatStart {
    let mut retry = next(store, start, "");
    retry.retry_of = Some(start.request_id.clone());
    retry
}

fn prepared(runs: &[ChatRun]) -> Vec<(String, String, UsageModel)> {
    runs.iter()
        .map(|run| {
            (
                run.id.clone(),
                "test".into(),
                UsageModel {
                    provider_id: "test".into(),
                    provider_name: "本地测试服务".into(),
                    model_id: format!("test-{}", run.member.id),
                    cli_context_window: None,
                    preset: None,
                },
            )
        })
        .collect()
}

#[test]
fn session_retry_recovers_stopped_host_and_failed_peer_after_reopen() {
    let (dir, mut store) = db();
    let (start, peer) = team_pair(&mut store, dir.path(), TaskMode::Create, true);
    let root = &start.request_id;
    let queued = queued(root, "未发送的队列");
    store.edit_queue(&queued, None).unwrap();
    store
        .discussion_feedback(root, root, &id(), "只给主持人的补充")
        .unwrap();
    store.team_post(root, "群里的交付位置", None, None).unwrap();
    store
        .agent_send(root, &peer.session_id, "请看私信")
        .unwrap();
    store.append_chat(root, "主持人进度").unwrap();
    store.append_chat(&peer.id, "成员的未完成内容").unwrap();
    store
        .chat_activity(
            &peer.id,
            &ToolActivity {
                call: "test".into(),
                phase: StepPhase::Completed,
                label: "完成文件检查".into(),
                input: "不应回放的参数".into(),
                output: "不应回放的输出".into(),
            },
        )
        .unwrap();
    store
        .finish_chat(
            &peer.id,
            ChatStatus::Failed,
            "Concurrency limit exceeded for user",
        )
        .unwrap();
    assert_eq!(
        store
            .task_retry_members(&request(&store, &start), None)
            .unwrap_err()
            .code,
        "chat_busy"
    );
    store.cancel_chat(root).unwrap();
    assert_eq!(
        store
            .finish_chat(root, ChatStatus::Completed, "已停止。")
            .unwrap()
            .status,
        ChatStatus::Cancelled
    );
    drop(store);
    let mut store = Store::open(&dir.path().join("chat.db")).unwrap();
    let retry = request(&store, &start);
    let runs = store.task_retry_members(&retry, None).unwrap();
    assert_eq!(runs.len(), 2);
    for run in &runs {
        let host = run.id == *root;
        let (personal, history) = store
            .task_retry_input(run, retry.expected_revision)
            .unwrap();
        let context = format!("{history}\n{}", personal.text);
        assert_eq!(personal.session.members, std::slice::from_ref(&run.member));
        assert_eq!(personal.session.project_id, start.session.project_id);
        assert_eq!(context.matches(&start.text).count(), 1);
        assert_eq!(
            context.matches("只给主持人的补充").count(),
            usize::from(host)
        );
        assert_eq!(context.contains("主持人进度"), host);
        assert_eq!(context.contains("成员的未完成内容"), !host);
        assert_eq!(context.contains("完成文件检查"), !host);
        assert!(context.contains("群里的交付位置") && context.contains("请看私信"));
        assert!(!context.contains("不应回放") && !context.contains("Concurrency limit"));
        assert!(!context.contains(&queued.text));
    }
    let models = prepared(&runs);
    let (receipt, resumed) = store.retry_task(&retry, None, &models).unwrap();
    assert!(receipt.created);
    assert_eq!(receipt.run.id, *root);
    assert_eq!(resumed.len(), 2);
    assert_eq!(store.active_work_count().unwrap(), 2);
    for (run, (key, _, model)) in resumed.iter().zip(&models) {
        assert_eq!(&run.id, key);
        assert_eq!(run.status, ChatStatus::Running);
        assert_eq!(run.session_retry_count(), 1);
        assert_eq!(
            run.resolved_model.as_ref().unwrap().model_id,
            model.model_id
        );
        assert_eq!(run.wake_count, None);
    }
    assert!(!store.retry_task(&retry, None, &models).unwrap().0.created);
    let page = store.chat_page(root, None).unwrap();
    assert_eq!(page.runs.len(), 1);
    assert_eq!(page.peers.len(), 1);
    assert_eq!(page.queued.unwrap()[0].request_id, queued.request_id);
    assert_eq!(
        page.entries
            .iter()
            .filter(|e| e.role == ChatRole::User)
            .count(),
        1
    );
    for run in &resumed {
        store.append_chat(&run.id, "本次真实交付").unwrap();
        store
            .finish_chat(&run.id, ChatStatus::Completed, "完成")
            .unwrap();
    }
    assert!(!store.retry_task(&retry, None, &[]).unwrap().0.created);
    let results = store.task_results(root, root).unwrap();
    assert_eq!(results.replies.len(), 2);
    assert!(results.replies.iter().all(|r| r.text == "本次真实交付"));
    assert!(
        store
            .task_retry_members(&request(&store, &start), None)
            .is_err()
    );
}

#[test]
fn session_retry_is_atomic_and_never_switches_models_or_retries_an_older_turn() {
    let (dir, mut store) = db();
    let (start, peer) = team_pair(&mut store, dir.path(), TaskMode::Create, false);
    let root = &start.request_id;
    for key in [root, &peer.id] {
        store
            .finish_chat(key, ChatStatus::Interrupted, "中断")
            .unwrap();
    }
    let retry = request(&store, &start);
    let mut models = prepared(&store.task_retry_members(&retry, None).unwrap());
    assert!(store.retry_task(&retry, None, &models[..1]).is_err());
    assert_eq!(store.active_work_count().unwrap(), 0);
    store.retry_task(&retry, None, &models).unwrap();
    for key in [root, &peer.id] {
        store
            .finish_chat(key, ChatStatus::Failed, "再次失败")
            .unwrap();
    }
    let again = request(&store, &start);
    models[1].2.model_id.push_str("-different");
    assert_eq!(
        store.retry_task(&again, None, &models).unwrap_err().code,
        "model_mismatch"
    );
    assert_eq!(store.active_work_count().unwrap(), 0);
    assert_eq!(
        store.chat_run(root).unwrap().unwrap().session_retry_count(),
        1
    );
    let mut wrong = again.clone();
    wrong.retry_of = Some(peer.id);
    assert!(store.task_retry_members(&wrong, None).is_err());
    wrong = again.clone();
    wrong.text = "不允许夹带新消息".into();
    assert!(store.task_retry_members(&wrong, None).is_err());
    change(&mut store, Command::NewChat { project_id: None }).unwrap();
    assert_eq!(
        store.task_retry_members(&again, None).unwrap_err().code,
        "conflict"
    );
    let later = next(&store, &start, "后续修改");
    store.begin_chat(later.clone(), "test".into()).unwrap();
    store
        .finish_chat(&later.request_id, ChatStatus::Failed, "中断")
        .unwrap();
    assert!(
        store
            .task_retry_members(&request(&store, &start), None)
            .is_err()
    );
}

#[test]
fn session_retry_keeps_deliveries_and_isolates_independent_members() {
    for mode in [TaskMode::Brainstorm, TaskMode::Create, TaskMode::Swarm] {
        let (dir, mut store) = db();
        let (start, peer) = team_pair(&mut store, dir.path(), mode, false);
        let root = &start.request_id;
        store.append_chat(root, "已交付的独立成果").unwrap();
        store
            .finish_chat(root, ChatStatus::Completed, "完成")
            .unwrap();
        store.append_chat(&peer.id, "我的进度").unwrap();
        store
            .finish_chat(&peer.id, ChatStatus::Interrupted, "意外退出")
            .unwrap();
        let retry = request(&store, &start);
        let runs = store.task_retry_members(&retry, None).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, peer.id);
        let (_, history) = store
            .task_retry_input(&runs[0], retry.expected_revision)
            .unwrap();
        assert!(history.contains("我的进度"));
        assert!(!history.contains("已交付的独立成果"));
        store.retry_task(&retry, None, &prepared(&runs)).unwrap();
        assert_eq!(
            store.chat_run(root).unwrap().unwrap().status,
            ChatStatus::Completed
        );
        store
            .finish_chat(&peer.id, ChatStatus::Completed, "完成")
            .unwrap();
        let output = store.task_results(root, root).unwrap();
        assert_eq!(output.replies.len(), 1);
        assert_eq!(output.replies[0].text, "已交付的独立成果");
    }
}

#[test]
fn session_retry_preserves_the_plan_and_does_not_vote_or_confirm_for_users() {
    for mode in [TaskMode::DiscussPlan, TaskMode::DiscussThenBuild] {
        let (dir, mut store) = db();
        let (start, peer) = team_pair(&mut store, dir.path(), mode, false);
        let root = &start.request_id;
        let plan = store
            .plan_action(root, "propose", None, "原定方案")
            .unwrap();
        let first = store.plan_action(root, "agree", plan.id, "").unwrap();
        for key in [root, &peer.id] {
            store.finish_chat(key, ChatStatus::Paused, "暂停").unwrap();
        }
        let retry = request(&store, &start);
        let runs = store.task_retry_members(&retry, None).unwrap();
        assert_eq!(runs.len(), 2);
        store.retry_task(&retry, None, &prepared(&runs)).unwrap();
        let now = store.chat_page(root, None).unwrap().plan.unwrap();
        assert_eq!(
            serde_json::to_value(first).unwrap(),
            serde_json::to_value(now).unwrap()
        );
        store.plan_action(&peer.id, "read", None, "").unwrap();
        assert!(
            store
                .plan_action(&peer.id, "agree", plan.id, "")
                .unwrap()
                .unanimous
        );
        for key in [root, &peer.id] {
            store
                .finish_chat(key, ChatStatus::Paused, "已达成一致")
                .unwrap();
        }
        assert!(
            store
                .task_retry_members(&request(&store, &start), None)
                .is_err()
        );
        assert_eq!(store.snapshot().unwrap().tasks.len(), 1);
    }
}

#[test]
fn session_retry_includes_a_reviewer_who_exited_without_a_vote() {
    let (dir, mut store) = db();
    let (start, peer) = team_pair(&mut store, dir.path(), TaskMode::DiscussPlan, false);
    let root = &start.request_id;
    let plan = store
        .plan_action(root, "propose", None, "同一版方案")
        .unwrap();
    store.plan_action(root, "agree", plan.id, "").unwrap();
    for key in [root, &peer.id] {
        store
            .finish_chat(key, ChatStatus::Completed, "过程结束")
            .unwrap();
    }
    let retry = request(&store, &start);
    let runs = store.task_retry_members(&retry, None).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].id, peer.id);
    store.retry_task(&retry, None, &prepared(&runs)).unwrap();
    let plan = store.plan_action(&peer.id, "read", None, "").unwrap();
    assert!(!plan.unanimous);
    assert!(
        store
            .plan_action(&peer.id, "agree", plan.id, "")
            .unwrap()
            .unanimous
    );
}

#[test]
fn session_retry_keeps_original_files_images_and_invites_without_exposing_host_feedback() {
    let (dir, mut store) = db();
    let (start, worker) = team_pair(&mut store, dir.path(), TaskMode::Create, true);
    let root = &start.request_id;
    for key in [root, &worker.id] {
        store.append_chat(key, "最初的个人交付").unwrap();
        store
            .finish_chat(key, ChatStatus::Completed, "完成")
            .unwrap();
    }
    let mut later = next(&store, &start, "只供主持人核对的反馈");
    let png = include_bytes!("../../../../../app/src-tauri/icons/icon.png");
    let picture = store.stage_chat_image("原图.png", png).unwrap();
    later.image_ids.push(picture.id.clone());
    let host = store.begin_chat(later.clone(), "test".into()).unwrap().run;
    let mut invite = current(&store, input());
    invite
        .session
        .project_id
        .clone_from(&start.session.project_id);
    invite.session.members = vec![worker.member];
    invite.text = "核对原始图纸".into();
    let joined = store
        .start_run(invite, "test".into(), None, RunOrigin::Peer(&host.id))
        .unwrap()
        .run;
    store
        .finish_chat(&host.id, ChatStatus::Cancelled, "已停止")
        .unwrap();
    store
        .finish_chat(&joined.id, ChatStatus::Failed, "未完成")
        .unwrap();
    let retry = request(&store, &later);
    let members = store.task_retry_members(&retry, None).unwrap();
    assert_eq!(members.len(), 2);
    for run in &members {
        let (message, history) = store
            .task_retry_input(run, retry.expected_revision)
            .unwrap();
        assert!(history.contains("最初的个人交付"));
        if run.id == host.id {
            assert_eq!(message.image_ids, later.image_ids);
            assert_eq!(message.text, later.text);
            assert_eq!(
                store.chat_image_data(&host.id, &picture.id).unwrap().bytes,
                png
            );
        } else {
            assert_eq!(run.id, joined.id);
            assert_eq!(message.text, "核对原始图纸");
            assert!(!history.contains(&later.text));
            assert!(message.image_ids.is_empty());
        }
    }
    store.retry_task(&retry, None, &prepared(&members)).unwrap();
    assert_eq!(store.agent_runs(&host.id).unwrap().len(), 2);
    assert_eq!(store.chat_page(root, None).unwrap().runs.len(), 2);
}

#[test]
fn session_retry_respects_capacity_archives_and_mcp_access_at_commit() {
    let (dir, mut store) = db();
    let (start, peer) = team_pair(&mut store, dir.path(), TaskMode::Create, false);
    let root = &start.request_id;
    for key in [root, &peer.id] {
        store
            .finish_chat(key, ChatStatus::Cancelled, "已停止")
            .unwrap();
    }
    change(&mut store, Command::SetMaxConcurrentRuns { limit: 1 }).unwrap();
    assert_eq!(
        store
            .task_retry_members(&request(&store, &start), None)
            .unwrap_err()
            .code,
        "busy"
    );
    change(&mut store, Command::SetMaxConcurrentRuns { limit: 2 }).unwrap();
    change(
        &mut store,
        Command::SetSessionArchived {
            session_id: root.clone(),
            archived: true,
        },
    )
    .unwrap();
    let mut archived = request(&store, &start);
    archived.session.archived = true;
    assert!(store.task_retry_members(&archived, None).is_err());
    change(
        &mut store,
        Command::SetSessionArchived {
            session_id: root.clone(),
            archived: false,
        },
    )
    .unwrap();
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let epoch = store.external_collaboration_epoch(None).unwrap();
    assert!(
        store
            .task_retry_members(&request(&store, &start), Some(epoch))
            .is_err()
    );
    let external = next(&store, &start, "外部发起的修改");
    let launch = RunOrigin::External {
        author: "local-mcp",
        epoch,
        images: &[],
    };
    store
        .start_run(external.clone(), "test".into(), None, launch)
        .unwrap();
    let child = selected_peer(&mut store, &external, vec![peer.member]).unwrap();
    for key in [&external.request_id, &child.id] {
        store
            .finish_chat(key, ChatStatus::Failed, "未完成")
            .unwrap();
    }
    let retry = request(&store, &external);
    let runs = store.task_retry_members(&retry, Some(epoch)).unwrap();
    let models = prepared(&runs);
    store
        .set_external_mcp_access(ExternalMcpAccess::Off)
        .unwrap();
    assert!(store.retry_task(&retry, Some(epoch), &models).is_err());
    assert_eq!(store.active_work_count().unwrap(), 0);
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    let new_epoch = store.external_collaboration_epoch(None).unwrap();
    assert!(store.retry_task(&retry, Some(epoch), &models).is_err());
    let current = request(&store, &external);
    assert_eq!(
        store
            .retry_task(&current, Some(new_epoch), &models)
            .unwrap()
            .1
            .len(),
        2
    );
}

#[test]
fn session_retry_handles_single_tasks_and_keeps_only_bounded_progress() {
    let (_dir, mut store) = db();
    let session = input().session;
    let root = session.id.clone();
    let task = WorkTask {
        session_id: root.clone(),
        mode: TaskMode::Single,
        goal: "检查项目".into(),
        host_id: None,
        source: None,
        team_name: None,
        start_members: vec![session.members[0].id.clone()],
        collaborators: vec![],
        preset: Default::default(),
        prompts: Default::default(),
    };
    let revision = change(&mut store, Command::SaveTask { session, task })
        .unwrap()
        .revision;
    let (start, _, _) = store.task_input(&root, revision).unwrap();
    store
        .start_run(
            start.clone(),
            "test".into(),
            None,
            RunOrigin::Task { epoch: None },
        )
        .unwrap();
    store.append_chat(&root, "已保留的前次交付").unwrap();
    store
        .finish_chat(&root, ChatStatus::Completed, "完成")
        .unwrap();
    let later = next(&store, &start, "继续补充");
    store.begin_chat(later.clone(), "test".into()).unwrap();
    let key = &later.request_id;
    store
        .append_chat(key, &"过大的旧内容".repeat(20_000))
        .unwrap();
    store.append_chat(key, "最新进度").unwrap();
    store
        .finish_chat(key, ChatStatus::Interrupted, "中断")
        .unwrap();
    let retry = request(&store, &later);
    let runs = store.task_retry_members(&retry, None).unwrap();
    let (message, history) = store.task_retry_input(&runs[0], revision).unwrap();
    assert_eq!(message.text, later.text);
    assert!(history.contains("已保留的前次交付") && history.contains("最新进度"));
    assert!(history.len() < 192 * 1024 && !history.contains("过大的旧内容"));
    store.retry_task(&retry, None, &prepared(&runs)).unwrap();
    assert_eq!(store.active_work_count().unwrap(), 1);
    assert_eq!(store.chat_page(&root, None).unwrap().runs.len(), 2);
}

#[test]
fn session_retry_keeps_file_changes_together_and_preserves_the_original_diff() {
    let (dir, mut store) = db();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let (start, peer) = team_pair(&mut store, &project, TaskMode::Create, true);
    let root = &start.request_id;
    let path = project.join("page.html");
    std::fs::write(&path, "初始内容\n").unwrap();
    let edit = |s: &mut Store, text: &str| {
        let mut capture = EditCapture::start(&project).unwrap();
        std::fs::write(&path, text).unwrap();
        let changes = capture.finish(&["page.html".into()].into()).unwrap();
        s.record_file_edits(&peer.id, &capture, &changes).unwrap();
    };
    edit(&mut store, "第一段进度\n");
    store
        .finish_chat(root, ChatStatus::Completed, "已交付")
        .unwrap();
    store
        .finish_chat(&peer.id, ChatStatus::Interrupted, "中断")
        .unwrap();
    let retry = request(&store, &start);
    let members = store.task_retry_members(&retry, None).unwrap();
    let (_, history) = store
        .task_retry_input(&members[0], retry.expected_revision)
        .unwrap();
    assert!(history.contains("page.html"));
    store.retry_task(&retry, None, &prepared(&members)).unwrap();
    edit(&mut store, "最终文件\n");
    store
        .finish_chat(&peer.id, ChatStatus::Completed, "完成")
        .unwrap();
    let query = WorkspaceQuery::TurnFile {
        run_id: peer.id,
        path: "page.html".into(),
        source: false,
    };
    let diff = store
        .workspace_read(root, None, query)
        .unwrap()
        .execute(dir.path())
        .unwrap();
    let WorkspaceResult::Preview {
        text: Some(text), ..
    } = diff
    else {
        panic!("没有记录本次变更")
    };
    assert!(text.contains("-初始内容") && text.contains("+最终文件"));
    assert!(!text.contains("第一段进度"));
}

#[test]
fn session_retry_does_not_start_half_a_team_during_a_browser_cooldown() {
    let (dir, mut store) = db();
    let (start, peer) = team_pair(&mut store, dir.path(), TaskMode::Create, true);
    store
        .finish_chat(&start.request_id, ChatStatus::Cancelled, "已停止")
        .unwrap();
    let mut error = AppError::new("browser_rate_limited", "稍后重试");
    error.retry_at_ms = Some(4_000_000_000_000);
    store
        .finish_chat_with_preview(
            &peer.id,
            ChatStatus::Failed,
            &error.message,
            None,
            Some(&error),
        )
        .unwrap();
    assert_eq!(
        store
            .task_retry_members(&request(&store, &start), None)
            .unwrap_err()
            .code,
        "browser_retry_wait"
    );
    assert_eq!(store.active_work_count().unwrap(), 0);
}
