use hanaloom_core::*;
use hanaloom_integrations::{chat_service::ChatService, providers};
use std::{
    fs,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

fn id() -> String {
    Uuid::new_v4().to_string()
}

#[track_caller]
fn wait_until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(25),
            "等待本地测试进程超时"
        );
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// 走真实的启动、停止、重试和结算路径。临时 CLI 只读标准输入，不连接外部模型。
#[test]
fn session_retry_relaunches_both_original_processes_once() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path();
    let package = app.join("node_modules").join("@openai").join("codex");
    let project = app.join("project");
    fs::create_dir_all(&package).unwrap();
    fs::create_dir(&project).unwrap();
    let entry = package.join("fixture.cjs");
    let version = adapter_install_version("codex").unwrap();
    fs::write(
        package.join("package.json"),
        serde_json::json!({
            "name":"@openai/codex", "version":version, "bin":"fixture.cjs"
        })
        .to_string(),
    )
    .unwrap();
    fs::write(&entry, r#"
const fs = require('node:fs');
const model = JSON.parse(process.argv.find(arg => arg.startsWith('model=')).slice(6));
const file = __dirname + '/' + model;
const text = fs.readFileSync(0,'utf8');
const retry = fs.existsSync(file);
fs.appendFileSync(file, JSON.stringify({text,cwd:process.cwd()})+'\n');
const output = text => console.log(JSON.stringify({type:'item.completed',item:{type:'agent_message',id:'out',text}}));
if (retry) {
    output('delivered-' + model);
    console.log(JSON.stringify({type:'turn.completed',usage:{input_tokens:8,output_tokens:2}}));
} else if (model === 'local-host') {
    output('progress-' + model);
    setInterval(() => {}, 1000);
} else {
    output('progress-' + model);
    console.log(JSON.stringify({type:'turn.completed',usage:{input_tokens:4,output_tokens:1}}));
    console.error('Concurrency limit exceeded for user, please retry later');
    process.exitCode = 7;
}
"#).unwrap();
    let mut store = Store::open(&app.join("chat.db")).unwrap();
    let (state, _) = store
        .observe_local_tools(vec![ToolInstallation {
            runtime_id: "codex".into(),
            version: version.into(),
            root: app.to_string_lossy().into(),
            entry: entry.to_string_lossy().into(),
            node_based: true,
        }])
        .unwrap();
    let provider = id();
    let state = providers::save(
        &mut store,
        state.revision,
        SaveProviderInput {
            id: provider.clone(),
            name: "本地测试".into(),
            base_url: "http://127.0.0.1:12345/v1".into(),
            protocol: ApiProtocol::OpenAiResponses,
            api_key: None,
            no_auth: true,
            auth_kind: AuthKind::ApiKey,
            runtime_ids: Some(vec!["codex".into()]),
            models: ["local-host", "local-peer"]
                .map(|name| ModelEntry {
                    id: name.into(),
                    name: name.into(),
                    source: "manual".into(),
                    capabilities: Default::default(),
                })
                .into(),
        },
    )
    .unwrap();
    let state = store
        .apply(Mutation {
            expected_revision: state.revision,
            command: Command::AddProject {
                path: project.to_string_lossy().into(),
            },
        })
        .unwrap();
    let [host, peer] = ["local-host", "local-peer"].map(|model| Member {
        mcp_ids: Some(vec![]),
        bindings: vec![],
        id: id(),
        name: model.into(),
        runtime: RuntimeKind("codex".into()),
        prompt: String::new(),
        reasoning: ReasoningEffort::OfficialDefault,
        permission: PermissionMode::Workspace,
        model: Some(ModelSelection {
            provider_id: provider.clone(),
            model_id: model.into(),
        }),
        native_model: None,
    });
    let root = id();
    let session = Session {
        id: root.clone(),
        title: "恢复任务".into(),
        project_id: state.active_project_id.unwrap(),
        archived: false,
        members: vec![host.clone()],
    };
    let task = WorkTask {
        session_id: root.clone(),
        host_id: Some(host.id.clone()),
        goal: "original-request".into(),
        mode: TaskMode::Create,
        source: None,
        team_name: None,
        start_members: vec![host.id, peer.id.clone()],
        collaborators: vec![peer],
        preset: Default::default(),
        prompts: Default::default(),
    };
    let revision = store
        .apply(Mutation {
            expected_revision: state.revision,
            command: Command::SaveTask {
                session: session.clone(),
                task,
            },
        })
        .unwrap()
        .revision;
    let shared = Arc::new(Mutex::new(Ok(store)));
    let service = ChatService::new(shared.clone(), app.join("runs"));
    service.start_task(&root, revision, None, |_| {}).unwrap();
    let page = || service.page(&root, None).unwrap();
    wait_until(|| {
        let p = page();
        assert_ne!(
            p.runs[0].status,
            ChatStatus::Failed,
            "{}",
            p.runs[0].message
        );
        p.peers[0].status == ChatStatus::Failed
            && p.entries.iter().any(|e| e.text == "progress-local-host")
    });
    let worker = page().peers[0].id.clone();
    service.cancel_group(&root).unwrap();
    wait_until(|| page().runs[0].status == ChatStatus::Cancelled);
    let revision = shared
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .snapshot()
        .unwrap()
        .revision;
    let retry = ChatStart {
        request_id: id(),
        expected_revision: revision,
        retry_of: Some(root.clone()),
        text: String::new(),
        session,
        image_ids: vec![],
    };
    assert!(service.start(retry.clone(), |_| {}).unwrap().created);
    assert!(!service.start(retry, |_| {}).unwrap().created);
    wait_until(|| {
        let p = page();
        assert_ne!(
            p.runs[0].status,
            ChatStatus::Failed,
            "{}",
            p.runs[0].message
        );
        assert_ne!(
            p.peers[0].status,
            ChatStatus::Failed,
            "{}",
            p.peers[0].message
        );
        p.runs[0].status == ChatStatus::Completed && p.peers[0].status == ChatStatus::Completed
    });
    let page = page();
    assert_eq!(page.runs.len(), 1);
    assert_eq!(page.peers.len(), 1);
    assert_eq!(page.peers[0].id, worker);
    let store = shared.lock().unwrap();
    let delivery = store.as_ref().unwrap().task_results(&root, &root).unwrap();
    assert_eq!(delivery.replies.len(), 2);
    // 同一运行号的原始用量和重试用量都计入，重复请求不能产生额外计费。
    assert_eq!(
        store
            .as_ref()
            .unwrap()
            .usage_overview()
            .unwrap()
            .counts
            .total,
        Some(25)
    );
    for model in ["local-host", "local-peer"] {
        let log = fs::read_to_string(package.join(model)).unwrap();
        let inputs = log
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(inputs.len(), 2);
        // Windows 临时目录可能用 8.3 短名，CLI 返回长名。两次都必须指向原目录。
        for input in &inputs {
            assert_eq!(
                fs::canonicalize(input["cwd"].as_str().unwrap()).unwrap(),
                fs::canonicalize(&project).unwrap()
            );
        }
        let text = inputs[1]["text"].as_str().unwrap();
        assert_eq!(text.matches("original-request").count(), 1);
        assert!(text.contains(&format!("progress-{model}")));
        assert!(
            delivery
                .replies
                .iter()
                .any(|r| r.text == format!("delivered-{model}"))
        );
    }
}
