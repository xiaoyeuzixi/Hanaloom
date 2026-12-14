use super::*;

pub(super) fn peer(
    store: &mut Store,
    parent: &ChatRun,
    name: &str,
    permission: PermissionMode,
) -> Result<ChatRun, AppError> {
    let mut request = current(store, input());
    request.session.project_id = parent.project_id.clone();
    request.session.members[0].name = name.into();
    request.session.members[0].permission = permission;
    request.text = format!("交给{name}的独立内容");
    store
        .start_run(request, "cli".into(), None, RunOrigin::Peer(&parent.id))
        .map(|s| s.run)
}

#[test]
fn automatic_invitations_preserve_the_provider_and_exact_model_at_registration() {
    let (_dir, mut store) = db();
    let first = id();
    let second = id();
    // 只检验配置身份与登记事务。不会启动 CLI 或连接任何模型服务。
    for provider_id in [&first, &second] {
        let provider = Provider {
            id: provider_id.clone(),
            name: provider_id.clone(),
            base_url: "https://example.invalid/v1".into(),
            protocol: ApiProtocol::OpenAiChat,
            auth_kind: AuthKind::ApiKey,
            credential: CredentialRef::None,
            models: ["one", "two"]
                .into_iter()
                .map(|key| ModelEntry {
                    id: key.into(),
                    name: key.into(),
                    source: "manual".into(),
                    capabilities: Default::default(),
                })
                .collect(),
            source: "manual".into(),
            tool_catalog_loaded: false,
        };
        change(
            &mut store,
            Command::SaveProvider {
                provider,
                runtime_ids: Some(vec!["codex".into(), "claudeCode".into()]),
            },
        )
        .unwrap();
    }
    let mut request = current(&store, input());
    let selected = ModelSelection {
        provider_id: first.clone(),
        model_id: "two".into(),
    };
    request.session.members[0].model = Some(selected.clone());
    let mismatched = UsageModel {
        cli_context_window: None,
        provider_id: first.clone(),
        provider_name: first.clone(),
        model_id: "one".into(),
        preset: None,
    };
    assert_eq!(
        store
            .start_run(
                request.clone(),
                "cli".into(),
                Some(mismatched),
                RunOrigin::User
            )
            .unwrap_err()
            .code,
        "model_mismatch"
    );
    let root = store.begin_chat(request, "cli".into()).unwrap().run;
    for selection in [
        None,
        Some(ModelSelection {
            provider_id: first.clone(),
            model_id: "one".into(),
        }),
        Some(ModelSelection {
            provider_id: second,
            model_id: "two".into(),
        }),
        Some(selected.clone()),
    ] {
        let mut next = current(&store, input());
        next.session.members[0].runtime = RuntimeKind("claudeCode".into());
        next.session.members[0].model = selection.clone();
        let child = store.start_run(next, "cli".into(), None, RunOrigin::Peer(&root.id));
        if selection.as_ref() == Some(&selected) {
            assert!(child.is_ok());
        } else {
            assert_eq!(child.unwrap_err().code, "agent_model");
        }
    }
    assert_eq!(store.agent_runs(&root.id).unwrap().len(), 2);
}

#[test]
fn team_room_is_scoped_and_receipts_follow_actual_reads() {
    let (_dir, mut store) = db();
    let root = store.begin_chat(input(), "cli".into()).unwrap().run;
    let client = peer(&mut store, &root, "前端", PermissionMode::Workspace).unwrap();
    let api = peer(&mut store, &root, "后端", PermissionMode::Workspace).unwrap();
    let review = peer(&mut store, &root, "审核", PermissionMode::ReadOnly).unwrap();
    let initial = store
        .agent_flow(&root.id, None, None)
        .unwrap()
        .signals
        .len();
    let seq = store
        .team_post(&review.id, "核对价格单位", None, Some("前端"))
        .unwrap();
    let private = store
        .agent_send(&review.id, "后端", "仅交给后端的细节")
        .unwrap();
    assert_eq!(store.pending_team_notice(&client, 0, 0).unwrap(), seq);
    assert_eq!(store.pending_team_notice(&client, seq, 0).unwrap(), 0);
    assert_eq!(
        store.pending_team_notice(&api, 0, 0).unwrap(),
        private as u32
    );
    assert_eq!(store.pending_team_notice(&review, 0, 0).unwrap(), 0);
    let reply = store
        .team_post(&client.id, "请提供分为单位的字段", Some(seq), Some("后端"))
        .unwrap();
    assert!(
        store
            .team_post(&api.id, "错误引用", Some(private as u32), None)
            .is_err()
    );
    let all = store.team_posts(&root.id, 0).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].to.as_deref(), Some("前端"));
    assert_eq!(all[1].reply_to, Some(seq));
    assert_eq!(all[1].sequence, reply);
    assert_eq!(
        store.agent_inbox(&api.id, 0).unwrap()[0].body,
        "仅交给后端的细节"
    );
    assert!(store.agent_inbox(&client.id, 0).unwrap().is_empty());
    let before = store.agent_flow(&root.id, None, None).unwrap().signals;
    assert_eq!(before.len(), initial + 1);
    assert!(
        before
            .iter()
            .all(|s| s.post.is_none() && s.preview.is_none())
    );
    for _ in 0..2 {
        store.team_received(&client.id, &all).unwrap();
        store.team_received(&review.id, &all).unwrap();
        store.team_received(&api.id, &all).unwrap();
    }
    let after = store.agent_flow(&root.id, None, None).unwrap().signals;
    assert_eq!(after.len(), before.len() + 4);
    assert!(after.iter().any(|s| s.target_run == api.id
        && s.source_run == client.id
        && s.post == Some(reply)
        && s.preview.as_deref() == Some("请提供分为单位的字段")));
    assert!(!after.iter().any(|s| s.source_run == s.target_run));
    let other = store
        .begin_chat(current(&store, input()), "cli".into())
        .unwrap()
        .run;
    assert!(store.team_received(&other.id, &all).is_err());
    assert!(
        store
            .team_post(&other.id, "跨任务引用", Some(seq), None)
            .is_err()
    );
    assert!(store.agent_send(&other.id, "前端", "其他组").is_err());
    assert!(store.team_posts(&other.id, 0).unwrap().is_empty());
    store.cancel_chat(&api.id).unwrap();
    assert!(store.team_post(&api.id, "迟到", None, None).is_err());
    assert!(store.team_received(&api.id, &all).is_err());
    assert!(
        store
            .team_post(&client.id, "对方已停止", None, Some("后端"))
            .is_err()
    );
    assert!(store.agent_send(&client.id, "后端", "对方已停止").is_err());
}

#[test]
fn public_assignments_are_scoped_atomic_and_visible_on_each_member() {
    use std::collections::BTreeMap;
    let (_dir, mut store) = db();
    let root = store.begin_chat(input(), "cli".into()).unwrap().run;
    let a = peer(&mut store, &root, "制作", PermissionMode::Workspace).unwrap();
    let b = peer(&mut store, &root, "制作", PermissionMode::Workspace).unwrap();
    let other = store
        .begin_chat(current(&store, input()), "cli".into())
        .unwrap()
        .run;
    let publish =
        |s: &mut Store, who: &str, roles| s.team_post_with_roles(who, "", None, None, &roles);
    for key in ["制作", &other.session_id] {
        assert!(
            publish(
                &mut store,
                &root.id,
                BTreeMap::from([(key.to_owned(), "画面｜背景".into())])
            )
            .is_err()
        );
    }
    for invalid in ["".into(), "职责\n另起一行".into(), "角".repeat(161)] {
        assert!(
            publish(
                &mut store,
                &root.id,
                BTreeMap::from([
                    (a.session_id.clone(), "界面｜控制条".into()),
                    (b.session_id.clone(), invalid)
                ])
            )
            .is_err()
        );
    }
    assert!(store.team_posts(&root.id, 0).unwrap().is_empty());
    assert!(store.team_roles(&root.id).unwrap().is_empty());
    publish(
        &mut store,
        &root.id,
        BTreeMap::from([
            (root.member.name.clone(), "集成｜index.html".into()),
            (a.session_id.clone(), "画面｜scene.js".into()),
            (b.session_id.clone(), "交互｜control.js".into()),
        ]),
    )
    .unwrap();
    publish(
        &mut store,
        &b.id,
        BTreeMap::from([(b.session_id.clone(), "交互｜键盘与触控".into())]),
    )
    .unwrap();
    let flow = store.agent_flow(&root.id, None, None).unwrap();
    assert_eq!(flow.roles.len(), 3);
    assert_eq!(flow.roles[&b.id], "交互｜键盘与触控");
    assert_eq!(flow.roles[&a.id], "画面｜scene.js");
    assert_eq!(store.team_role(&b).unwrap().as_ref(), flow.roles.get(&b.id));
    assert!(store.team_roles(&other.id).unwrap().is_empty());
    assert_eq!(
        store
            .round_activity(&root.id)
            .unwrap()
            .iter()
            .find(|m| m.run_id == a.id)
            .unwrap()
            .role
            .as_ref(),
        flow.roles.get(&a.id)
    );
    assert_eq!(
        store
            .member_inspection(&root.session_id, &b.member.id, Some(&b.id))
            .unwrap()
            .role
            .as_ref(),
        flow.roles.get(&b.id)
    );
    let posts = store.team_posts(&root.id, 0).unwrap();
    assert_eq!(posts.len(), 2);
    assert!(posts[0].text.contains("交互｜control.js"));
    store.cancel_chat(&b.id).unwrap();
    assert!(
        publish(
            &mut store,
            &b.id,
            BTreeMap::from([(b.session_id.clone(), "改动".into())])
        )
        .is_err()
    );
    assert_eq!(store.team_roles(&root.id).unwrap(), flow.roles);
}

#[test]
fn room_paging_keeps_latest_feedback_and_rejects_ambiguous_names() {
    let (_dir, mut store) = db();
    let root = store.begin_chat(input(), "cli".into()).unwrap().run;
    let a = peer(&mut store, &root, "制作", PermissionMode::Workspace).unwrap();
    let b = peer(&mut store, &root, "制作", PermissionMode::Workspace).unwrap();
    assert_eq!(
        store
            .agent_send(&root.id, "制作", "给谁？")
            .unwrap_err()
            .code,
        "agent_ambiguous"
    );
    assert!(
        store
            .agent_send(&root.id, &b.session_id, "只给第二位")
            .is_ok()
    );
    assert!(store.agent_inbox(&a.id, 0).unwrap().is_empty());
    for i in 0..70 {
        store
            .team_post(&a.id, &format!("更新 {i}"), None, Some(&b.session_id))
            .unwrap();
    }
    let first = store.team_posts(&root.id, 0).unwrap();
    let second = store
        .team_posts(&root.id, first.last().unwrap().sequence)
        .unwrap();
    let tail = store
        .team_posts(&root.id, second.last().unwrap().sequence)
        .unwrap();
    assert_eq!((first.len(), second.len(), tail.len()), (32, 32, 6));
    let recent = store.team_page(&root.id, None).unwrap();
    assert_eq!(recent.len(), 32);
    assert_eq!(recent[0].text, "更新 38");
    assert_eq!(recent[31].text, "更新 69");
    store.team_received(&b.id, &recent).unwrap();
    store.team_received(&b.id, &first).unwrap();
    store.team_received(&b.id, &second).unwrap();
    assert_eq!(
        store
            .agent_flow(&root.id, None, None)
            .unwrap()
            .signals
            .iter()
            .filter(|s| s.post.is_some())
            .count(),
        70
    );
}

#[test]
fn equal_request_and_session_ids_do_not_publish_direct_conversations() {
    let (_dir, mut store) = db();
    let mut request = input();
    request.request_id.clone_from(&request.session.id);
    let root = store.begin_chat(request, "cli".into()).unwrap().run;
    let a = peer(&mut store, &root, "协作", PermissionMode::Workspace).unwrap();
    store.append_chat(&root.id, "只给用户").unwrap();
    store
        .finish_chat(&root.id, ChatStatus::Completed, "")
        .unwrap();
    assert!(!store.team_member(&root).unwrap());
    assert!(
        store
            .agent_output(&a.id, &root.session_id)
            .unwrap()
            .1
            .is_none()
    );
    assert!(store.agent_result_read(&a.id, &root.id).is_err());
}

#[test]
fn nested_agents_exchange_messages_without_sharing_private_history() {
    let (_dir, mut store) = db();
    let root = store.begin_chat(input(), "test".into()).unwrap().run;
    let version = store.snapshot().unwrap().revision;
    let a = peer(&mut store, &root, "核查", PermissionMode::Workspace).unwrap();
    let b = peer(&mut store, &a, "复核", PermissionMode::ReadOnly).unwrap();
    let c = peer(&mut store, &root, "检查", PermissionMode::ReadOnly).unwrap();
    assert_eq!(store.active_work_count().unwrap(), 4);
    assert_eq!(store.agent_runs(&b.id).unwrap().len(), 4);
    assert_eq!(store.active_peers(&root.id).unwrap().len(), 3);
    let s = store.snapshot().unwrap();
    assert_eq!(version, s.revision);
    assert_eq!(s.sessions.len(), 1);
    assert_eq!(s.active_session_id.as_ref(), Some(&root.session_id));
    let seq = store.agent_send(&b.id, &c.session_id, "检查文件").unwrap();
    store.agent_send(&a.id, &c.session_id, "已更新").unwrap();
    assert_eq!(store.agent_inbox(&c.id, 0).unwrap().len(), 2);
    let inbox = store.agent_inbox(&c.id, seq as u32).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].body, "已更新");
    assert_eq!(inbox[0].sender, a.session_id);
    assert!(store.agent_inbox(&b.id, 0).unwrap().is_empty());
    assert!(store.agent_send(&b.id, &b.session_id, "自己").is_err());
    assert!(store.agent_send(&b.id, &c.session_id, "  ").is_err());
    store.append_chat(&root.id, "仅主会话可见").unwrap();
    assert_eq!(store.agent_output(&b.id, &root.session_id).unwrap().1, None);
    assert!(
        !store
            .chat_context(&b.session_id)
            .unwrap()
            .contains("仅主会话可见")
    );
    store.append_chat(&b.id, "检查完成").unwrap();
    store.finish_chat(&b.id, ChatStatus::Completed, "").unwrap();
    assert_eq!(
        store
            .agent_output(&a.id, &b.session_id)
            .unwrap()
            .1
            .as_deref(),
        Some("检查完成")
    );
    store.agent_result_read(&a.id, &b.id).unwrap();
    let flow = store.agent_flow(&root.id, None, None).unwrap();
    assert_eq!(flow.signals.len(), 6);
    assert_eq!(flow.signals[0].kind, AgentSignalKind::Start);
    assert_eq!(flow.signals[3].kind, AgentSignalKind::Message);
    assert_eq!(flow.signals[3].source_run, b.id);
    assert_eq!(flow.signals[3].target_run, c.id);
    assert_eq!(flow.signals[5].kind, AgentSignalKind::Result);
    assert_eq!(flow.signals[5].source_run, b.id);
    assert_eq!(flow.signals[5].target_run, a.id);
    assert!(!serde_json::to_string(&flow).unwrap().contains("检查文件"));
    assert_eq!(
        store
            .agent_flow(&root.id, Some(flow.signals[3].sequence), None)
            .unwrap()
            .signals
            .len(),
        2
    );
    assert_eq!(
        store
            .agent_flow(&root.id, None, Some(flow.signals[3].sequence))
            .unwrap()
            .signals
            .len(),
        3
    );
    assert!(
        store
            .agent_flow(&b.id, None, None)
            .unwrap()
            .signals
            .is_empty()
    );
    let page = store.chat_page(&root.session_id, None).unwrap();
    assert_eq!(page.peers.len(), 3);
    assert_eq!(page.entries.len(), 2);
    assert!(
        store
            .member_inspection(&root.session_id, &b.member.id, Some(&b.id))
            .is_ok()
    );
    assert!(store.agent_send(&b.id, &c.session_id, "已结束").is_err());
    store.stop_work_for_exit().unwrap();
    assert_eq!(store.active_work_count().unwrap(), 0);
    assert_eq!(
        store.chat_run(&b.id).unwrap().unwrap().status,
        ChatStatus::Completed
    );
    assert_eq!(
        store.chat_run(&a.id).unwrap().unwrap().status,
        ChatStatus::Cancelled
    );
}

#[test]
fn sending_to_a_finished_member_never_restarts_it() {
    let (_dir, mut store) = db();
    let root = store.begin_chat(input(), "test".into()).unwrap().run;
    let first = peer(&mut store, &root, "作者", PermissionMode::Workspace).unwrap();
    store.append_chat(&first.id, "草稿内容").unwrap();
    store
        .finish_chat(&first.id, ChatStatus::Completed, "")
        .unwrap();
    let mut again = current(&store, input());
    again.session.id = first.session_id.clone();
    again.session.members = vec![first.member.clone()];
    again.text = "继续上一次".into();
    assert_eq!(
        store
            .apply(Mutation {
                expected_revision: again.expected_revision,
                command: Command::SaveSession {
                    session: again.session.clone()
                }
            })
            .unwrap_err()
            .code,
        "agent_unavailable"
    );
    assert!(store.begin_chat(again.clone(), "cli".into()).is_err());
    assert!(
        store
            .start_run(again, "cli".into(), None, RunOrigin::Peer(&root.id))
            .is_err()
    );
    assert!(
        store
            .agent_send(&root.id, &first.session_id, "继续")
            .is_err()
    );
    assert_eq!(store.active_work_count().unwrap(), 1);
    assert_eq!(store.agent_runs(&root.id).unwrap().len(), 2);
    let (prior, reply) = store.agent_output(&root.id, &first.session_id).unwrap();
    assert_eq!(prior.id, first.id);
    assert_eq!(reply.as_deref(), Some("草稿内容"));
}

#[test]
fn permissions_and_scope_hold_at_commit_and_after_stop() {
    let (_dir, mut store) = db();
    let root = store.begin_chat(input(), "test".into()).unwrap().run;
    assert!(peer(&mut store, &root, "拒绝", PermissionMode::Full).is_err());
    let child = peer(&mut store, &root, "只读", PermissionMode::ReadOnly).unwrap();
    assert!(peer(&mut store, &child, "拒绝", PermissionMode::Workspace).is_err());
    let other = store
        .begin_chat(current(&store, input()), "test".into())
        .unwrap()
        .run;
    assert!(store.agent_target(&other.id, &child.session_id).is_err());
    assert!(
        store
            .agent_send(&child.id, &other.session_id, "越界")
            .is_err()
    );
    assert!(
        change(
            &mut store,
            Command::SetSessionArchived {
                session_id: root.session_id.clone(),
                archived: true
            }
        )
        .is_err()
    );
    store.cancel_chat(&root.id).unwrap();
    let other_child = peer(&mut store, &child, "继续工作", PermissionMode::ReadOnly).unwrap();
    assert!(
        store
            .agent_send(&child.id, &root.session_id, "晚到")
            .is_err()
    );
    assert_eq!(store.agent_runs(&child.id).unwrap().len(), 3);
    let active = store.active_peers(&root.id).unwrap();
    assert!(active.contains(&child.id) && active.contains(&other_child.id));
}

#[test]
fn shared_capacity_does_not_create_pending_jobs_or_steal_focus() {
    let (_dir, mut store) = db();
    change(&mut store, Command::SetMaxConcurrentRuns { limit: 2 }).unwrap();
    let root = store
        .begin_chat(current(&store, input()), "test".into())
        .unwrap()
        .run;
    let child = peer(&mut store, &root, "第一位", PermissionMode::Workspace).unwrap();
    assert_eq!(
        peer(&mut store, &root, "第二位", PermissionMode::Workspace)
            .unwrap_err()
            .code,
        "busy"
    );
    assert_eq!(store.active_work_count().unwrap(), 2);
    store
        .finish_chat(&child.id, ChatStatus::Completed, "")
        .unwrap();
    peer(&mut store, &root, "第二位", PermissionMode::Workspace).unwrap();
    assert_eq!(store.snapshot().unwrap().sessions.len(), 1);
}
