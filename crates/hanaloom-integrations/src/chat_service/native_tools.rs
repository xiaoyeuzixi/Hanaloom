//! 每个 CLI 仅持有自己的回环端点。身份来自本次启动，任何工具参数都不能覆盖它。
use super::{
    ChatService, Notify, PreparedChat,
    available_tools::{AvailableTools, PageLease, ToolReply, stopped},
    peers, team_tools,
};
use crate::browser_tool::BrowserLease;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use hanaloom_core::{AppError, ChatRun, StepPhase, TaskMode, TeamPlan, ToolActivity};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::sync::oneshot;

struct Runtime {
    service: ChatService,
    run: ChatRun,
    notify: Notify,
    cancel: Arc<AtomicBool>,
    authorization: String,
    external_epoch: Option<u64>,
    tools: AvailableTools,
    catalog: Vec<Value>,
    discussion: bool,
    read_to: Arc<AtomicU32>,
    inbox_to: Arc<AtomicU32>,
    feedback: crate::chat::UserUpdates,
    grants: Arc<std::sync::Mutex<team_tools::Grants>>,
    #[cfg(windows)]
    workspace: Option<Arc<crate::workspace_host::Workspace>>,
}

pub(super) struct Guard {
    pub(super) guide: String,
    close: Option<oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

/// 对照当前成员实际收到的正文和已表达的立场，避免每条回执都要求重新阅读、重新表态。
fn plan_hint(plan: &TeamPlan, caller: &str) -> &'static str {
    if plan.unanimous {
        return if plan.advisory {
            "全员已认可同一版推荐方案，直接结束，无需用户确认，不进入制作。"
        } else {
            "全员已认可，请立即结束讨论，等用户确认制作。"
        };
    }
    if plan.text.is_none() {
        return "商定后用 team_plan propose 记录共同方案。更新时带上当前 id。";
    }
    let me = plan.members.iter().find(|m| m.run_id == caller);
    if !me.is_some_and(|m| m.read) {
        return "请用 team_plan read 查看当前方案，再独立表态。";
    }
    if me.is_some_and(|m| !m.agreed && m.objection.is_none()) {
        return "已收到当前方案。独立核对正文、约束和关键推导，认可用 agree，有实质问题用 object 说明原因和改法。请带当前 id。";
    }
    if plan.members.iter().any(|m| m.objection.is_some()) {
        return "只解决具体异议。若解释清楚，提出异议的人可以直接改为 agree。确需修改时合并更新方案。";
    }
    "你已认可，无需重复表态。用 team_chat 等待变化，只有方案变更才需要重新审阅。"
}

/// 挂载目录和本轮工具说明共用同一份能力清单。说明不进入会话原文，也不替模型调用工具。
fn guide(run: &ChatRun, catalog: &[Value], teammates: &[String], mode: Option<TaskMode>) -> String {
    let has = |name: &str| catalog.iter().any(|t| t["name"] == name);
    let mut text = String::from(
        "[Hanaloom 内置工具说明]\n按用户意图使用本轮工具，以回执为准。一次调用出错不代表任务失败。看清原因，自行修正参数或换可用方法继续，不原样反复尝试。写入、发信、启动等结果不明时先核对，避免重复操作。尊重权限与用户停止。",
    );
    text.push_str("\n未经授权不要翻查其他项目、其他会话或应用数据库。文件丢失时先核对本项目变更和备份，无法恢复就说明情况，不要复制其他项目顶替。");
    if !mode.is_some_and(TaskMode::read_only) {
        text.push_str("\n沿用项目原有结构。新建单页作品默认共用根目录 index.html。交叉改动前在群里对齐入口、接口和修改范围，复用同版本的验证结果。临时数据用本轮临时目录（PowerShell 的 $env:TEMP 或 Python tempfile），测试勿覆盖正式入口。交付前核对文件清单，仅清理自己创建且确认无用的副本、探针和截图。");
    }
    if has("project_git") {
        text.push_str("\n写代码、网页、脚本、配置或测试前调用一次 project_git({})，全队共用实际项目仓库。回执已核对仓库，hasCommits=false 表示新库无历史，跳过 git log。只读讨论、审阅或用户明确不要 Git 时不建库。不另建子仓库。保留已有改动，未经用户要求不暂存、提交、切分支、配置远端或推送。交付前只核对自己的变更。");
        if has("project_create") {
            text.push_str("若为新项目工作，可用 project_git({\"projectId\":\"本轮新项目 ID\"}) 指定 project_create 或 task_create 回执中的项目。只负责组队时，由实际写代码的成员在任务项目里调用。");
        } else {
            text.push_str("你已绑定团队项目，project_git 只传空对象 {}。无需查询或填写项目 ID、目录名或路径。");
        }
    }
    if has("team_chat") && has("project_preview") {
        text.push_str("\nteam_chat 和本机联调回执中的 recentChecks 只列队友近期收到的写请求状态。先对照版本和测试目标，复用已有证据，状态码不能单独证明验收通过。");
    }
    if has("task_start") {
        text.push_str("\n用户要求组队、集群或头脑风暴时，通过 Hanaloom 工具创建可见团队和任务。team_save 可通过 members 设置成员名称和可选提示词，或通过 count 批量创建。成员沿用当前服务和模型。task_create 传回执中的 teamId，用 startAll=true 选全员或 startMembers 选成员 ID。若本轮用户正文就是完整任务，可用 useUserMessage=true 原样转交并省略 goal。若还包含建组指令、私密内容或依赖历史，请只把要交给成员的目标、约束和验收要求写入 goal。");
        text.push_str(team_tools::MODES);
        text.push_str("10 位及以上工作成员只用 swarm。task_create 的 host=true 额外添加主持人，false 为自主协作。省略时仅 10 人起且名单有空位的集群默认开启。集群含主持人最多 400 人。members 可混用单人 name 和批量 prefix、count，各批按前缀独立编号。");
        text.push_str("保存不等于启动，用户要求执行时用 task_start 传入任务回执的 sessionId。task_read 可查看真实进度、群聊和成员结果，waitSeconds=30 可等待。只保存、只询问时不要启动。成员被用户停止后尊重停止操作，不要自行另建任务接替。");
        if run.project_id.is_empty() && has("project_create") {
            text.push_str("\n当前未关联项目。task_create 会以任务标题在用户目录 Hanaloom/Projects 下新建独立项目。需要自定目录名时，可先用 project_create 并传递 projectId。当前临时目录不用于交付。");
        } else if has("project_create") {
            text.push_str("\n任务默认在当前项目执行。用户要求新子项目时，可用 project_create 并传递返回的 projectId。");
        }
    }
    if mode == Some(TaskMode::Brainstorm) {
        text.push_str("\n独立找灵感，按用户要求构思。team_chat({}) 仅可查收用户补充。直接在最终回复中给出自己的想法，用户会看到每个人的原文。");
    } else if has("team_chat") {
        text.push_str(&format!(
            "\n你是 {}。已加入同一任务的队友为 {}。",
            json!(run.member.name),
            json!(teammates)
        ));
        if !teammates.is_empty() {
            text.push_str("无需再次查名单、建组或逐个邀请。");
        }
        text.push_str("\n分工以用户要求为准，未指定的由团队自主决定。team_chat 可发群消息或读取新消息，roles 可公开已约定的职责，yourRole 是你的公开职责。不要公开私人提示。agent_send 可发私信，agent_read 可收私信或读取指定成员的交付。");
        text.push_str(
            "\n会话直接展示最终结果。遵守用户要求的格式。已有共同方案时不要在最终回复里重复粘贴。",
        );
        text.push_str("\nagent_wait 可等待私信、指定成员或全部队友的结果。pending 列出尚未交付的人。等待不会催促或重启成员。最终答复会结束你的运行，不会代替群聊。");
        if mode.is_some_and(TaskMode::reviews_plan) {
            text.push_str("\n只读讨论用 team_chat 交流，等观点用 team_chat({\"waitSeconds\":40})，replyTo 可引用发言的 sequence。agent_wait 等最终交付，等人期间有新群聊也会提前返回 discussion，发言不等于交付。不要把无人响应说成达成一致。");
        } else {
            text.push_str("\n发给你的用户补充可在 team_chat 查收。交付前查收一次新消息。用验收条件判断是否完成，已有验证结果在对应文件未变化时可复用。仅针对具体缺陷返工，不用等所有队友回复同一句确认。已取回队友最新交付且 canFix=true 时，可用 agent_wake 的 issue 说明缺陷、复现方法和预期。");
        }
        text.push_str("\n上游请求临时失败时 Hanaloom 在原请求中最多重连 5 次。team_chat 的 recovery 会列出需要帮助的成员。你也可以用 agent_read 或 agent_list 查看。仍需要对方时，只有 canWake=true 才可用 agent_wake({\"agent\":\"队友名\"}) 主动唤醒，随后核对状态。每人最多唤醒 5 次，全队共用 wakeCount。不要重建成员、绕过停止、重复执行或空等，无法恢复时说明缺项。");
    }
    if has("team_plan") {
        if mode == Some(TaskMode::DiscussPlan) {
            text.push_str("\n讨论方案只给建议。使用 team_plan propose 提交共同推荐方案。全员认可即交付，无需用户确认，不制作。");
        } else {
            text.push_str("\n讨论后制作期间只读。用 team_plan propose 记录用户确认后直接执行的完整任务，保留原始要求、设计、流程、分工、约束和验收办法。不能代用户确认或另开制作任务。全员认可后等用户确认。");
        }
        text.push_str("\n每个人包括记录人都要独立判断同一版方案。team_plan({\"action\":\"read\"}) 查看最新 id、正文和意见。认可用 team_plan({\"action\":\"agree\",\"id\":实际数字})，有实质问题用 team_plan({\"action\":\"object\",\"id\":实际数字,\"text\":\"问题、依据和改法\"}) 一并列明。不得为了结束而同意。群聊说同意不算表态。");
        text.push_str("\n有异议时只解决分歧。解释后认可原方案可直接 agree。确需更改或用户补充要求时，合并处理，用 propose 带最新 id 和完整 text 更新，全员重新确认。不要为了润色、补参数反复改方案。需要用户取舍时说清冲突、选项和推荐理由，不要在同一分歧上打转。");
        text.push_str("\n表态后不再重复发言或催票。需要等队友时用 team_chat({\"waitSeconds\":40}) 查收变化，别循环读同一份方案。尚未表态便离开的队友可按 recovery 邀请回来。只有 unanimous=true 才表示全员认可，看到后立即简短结束。");
    }
    #[cfg(windows)]
    {
        text.push_str("\nWindows 终端直接写 PowerShell 命令，省略 shell 参数，不用 bash/WSL。编辑用原生补丁工具，读中文用 Get-Content -Encoding utf8。可选路径先 Test-Path，npm 用 npm.cmd。多行 JavaScript 用 PowerShell 单引号 here-string 通过管道交给 node -，避免 node -e 多层引号。");
        if run.member.permission != hanaloom_core::PermissionMode::Full {
            text.push_str("受限 PowerShell 不支持任意 .NET 方法，使用原生命令或项目已有脚本。不要反复试探系统程序。");
        }
    }
    for (name, purpose) in [
        (
            "project_preview",
            "在临时页面检查现有入口。静态预览不接后端。表单联调用运行中的本项目测试服务，例如 {\"localPort\":8765,\"image\":false,\"steps\":[{\"action\":\"click\",\"selector\":\"#save\"}]}，核对 network、observations 和 errors，切忌重复提交。每次独立打开，最多 12 步。美术检查查看附图，三维作品用 orbit=true。imageAttached=false 只能确认测量结果。无需另写探针页面",
        ),
        ("web_search", "联网搜索"),
        ("web_read", "读取网页正文"),
        (
            "browser_page",
            "查看和操作网页，独立采集页仅放行同源 GET/HEAD",
        ),
        ("desktop_window", "查看和操作获授权的桌面窗口"),
    ] {
        if has(name) {
            text.push_str(&format!("\n{name} 可{purpose}。"));
        }
    }
    text.push_str("\n[/Hanaloom 内置工具说明]\n\n");
    text
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            let _ = close.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"name":name,"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
}

fn git_tool(can_create: bool) -> Value {
    let fields = if can_create {
        json!({"projectId":{"type":"string","description":"默认省略。仅切换到本轮刚创建的项目时传回执里的项目 ID，不接受路径。"}})
    } else {
        json!({})
    };
    tool(
        "project_git",
        "写代码前用空对象 {} 检查已绑定项目的 Git。已有仓库直接沿用，否则初始化本地 main。无提交、推送或分支切换。",
        fields,
        &[],
    )
}

/// 独立构思只有用户补充这一条单向通道。两个方案模式共用同一份读写与表态契约。
fn member_tools(mode: Option<TaskMode>) -> Vec<Value> {
    if mode == Some(TaskMode::Brainstorm) {
        return vec![tool(
            "team_chat",
            "仅查收用户给本次构思补充的要求。传空对象 {}，不能发言或查看其他成员。",
            json!({}),
            &[],
        )];
    }
    let mut tools = peers::catalog(mode.is_none_or(|m| m == TaskMode::Single));
    if mode.is_some_and(TaskMode::reviews_plan) {
        tools.push(tool(
        "team_plan",
        "共同维护一份方案。propose 提交完整 text，修订带最新 id。read 查看正文、id 和意见。每人对同一版用 agree 认可或用 object 说明异议和改法。改稿或收到用户新要求后，旧表态失效。unanimous=true 即结束讨论。",
        json!({
            "action":{"type":"string","enum":["read","propose","agree","object"]},
            "id":{"type":"integer","minimum":1,"description":"当前方案或用户意见的 id。首次提交且 id 为空时省略"},
            "text":{"type":"string","maxLength":20000,"description":"propose 提交完整方案，object 说明具体异议"}
        }),
        &["action"],
        ));
    }
    tools
}

impl ChatService {
    fn message_cursors(&self, run: &ChatRun) -> Result<super::MessageCursors, AppError> {
        self.jobs
            .lock()
            .map_err(|_| super::jobs_error())?
            .get(&run.id)
            .ok_or_else(stopped)?
            .cursors(&run.id)
    }

    pub(super) fn attach_tools(
        &self,
        prepared: &mut PreparedChat,
        run: &ChatRun,
        cancel: Arc<AtomicBool>,
        notify: Notify,
        external_epoch: Option<u64>,
    ) -> Result<Guard, AppError> {
        let (settings, mode, host_continuation) = self.with_store(|s| {
            let state = s.dispatch_snapshot()?;
            let task = state.task(run.root_session());
            let host_continuation = run.team_continuation == Some(true)
                && run.peer.is_none()
                && task.and_then(|t| t.host_id.as_ref()) == Some(&run.member.id);
            Ok((state.desktop_tools, task.map(|t| t.mode), host_continuation))
        })?;
        // 用户交给主会话的具体窗口、标签页不会转交给协作者。
        let shared = run.peer.is_none() && !run.independent;
        let user_control = shared && external_epoch.is_none();
        let page = self
            .browser
            .as_ref()
            .filter(|_| settings.browser_control)
            .map(|host| {
                let lease = user_control.then(|| host.lease(&run.session_id)).flatten();
                PageLease {
                    host: host.clone(),
                    session: run.root_session().into(),
                    lease: BrowserLease(std::sync::Mutex::new(lease)),
                    run: run.id.clone(),
                }
            });
        let desktop = (user_control && settings.desktop_control).then(|| run.session_id.clone());
        let tools = AvailableTools::load(
            self,
            run,
            settings.browser_control,
            page,
            desktop,
            user_control,
        )?;
        let single = mode.is_none_or(|m| m == TaskMode::Single);
        let mut catalog = member_tools(mode);
        if run.member.permission != hanaloom_core::PermissionMode::ReadOnly
            && (shared || !run.project_id.is_empty())
        {
            catalog.push(git_tool(shared));
        }
        if shared {
            catalog.extend(team_tools::catalog(
                single,
                run.member.permission != hanaloom_core::PermissionMode::ReadOnly,
            ));
        }
        catalog.extend(tools.catalog());
        let teammates = if single || run.independent {
            Vec::new()
        } else {
            self.with_store(|s| {
                let team = s.team_presence(run.root_run())?;
                let mut names = std::collections::HashSet::new();
                let mut duplicates = std::collections::HashSet::new();
                for m in &team {
                    if !names.insert(&m.name) {
                        duplicates.insert(&m.name);
                    }
                }
                Ok(team
                    .iter()
                    .filter(|m| m.run_id != run.id)
                    .map(|m| {
                        if duplicates.contains(&m.name) {
                            m.agent.clone()
                        } else {
                            m.name.clone()
                        }
                    })
                    .collect::<Vec<_>>())
            })?
        };
        let unavailable = || AppError::new("tools_start", "无法启动本次会话的本机工具服务。");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|_| unavailable())?;
        listener.set_nonblocking(true).map_err(|_| unavailable())?;
        let url = format!(
            "http://{}/mcp",
            listener.local_addr().map_err(|_| unavailable())?
        );
        let token = uuid::Uuid::new_v4().to_string();
        prepared.mount_tools(
            &url,
            &token,
            &mut catalog,
            run.member.permission == hanaloom_core::PermissionMode::ReadOnly,
            host_continuation,
        )?;
        let guide = guide(run, &catalog, &teammates, mode);
        let cursors = if single {
            super::MessageCursors::default()
        } else {
            self.message_cursors(run)?
        };
        let state = Arc::new(Runtime {
            service: self.clone(),
            run: run.clone(),
            notify,
            cancel,
            authorization: format!("Bearer {token}"),
            external_epoch,
            tools,
            catalog,
            discussion: mode.is_some_and(hanaloom_core::TaskMode::read_only),
            read_to: cursors.public,
            inbox_to: cursors.private,
            feedback: self
                .jobs
                .lock()
                .map_err(|_| super::jobs_error())?
                .get(&run.id)
                .ok_or_else(stopped)?
                .feedback
                .clone(),
            grants: Arc::default(),
            #[cfg(windows)]
            workspace: prepared.workspace(),
        });
        if !single {
            // 复用现有消息通知。没有新事件时不查库，也不让回调延长工具或工作区的生命周期。
            let weak = Arc::downgrade(&state);
            let mut receiver = self.team_changes(&run.id)?;
            receiver.mark_changed();
            let changes = std::sync::Mutex::new(receiver);
            let notified = AtomicU32::new(0);
            prepared.bind_team_notice(move || {
                let Some(runtime) = weak.upgrade() else {
                    return false;
                };
                let Ok(mut updates) = changes.lock() else {
                    return false;
                };
                if !updates.has_changed().unwrap_or(false) || runtime.cancel.load(Ordering::Acquire)
                {
                    return false;
                }
                updates.borrow_and_update();
                let previous = notified.load(Ordering::Acquire);
                let seq = runtime
                    .service
                    .with_store(|s| {
                        s.pending_team_notice(
                            &runtime.run,
                            previous.max(runtime.read_to.load(Ordering::Acquire)),
                            previous.max(runtime.inbox_to.load(Ordering::Acquire)),
                        )
                    })
                    .unwrap_or_default();
                seq > notified.fetch_max(seq, Ordering::AcqRel)
            });
        }
        let app = Router::new().route("/mcp", post(receive)).with_state(state);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| unavailable())?;
        let listener = {
            let _context = runtime.enter();
            tokio::net::TcpListener::from_std(listener).map_err(|_| unavailable())?
        };
        let (close, end) = oneshot::channel();
        let worker = std::thread::Builder::new()
            .name("hanaloom-tools".into())
            .spawn(move || {
                runtime.block_on(async move {
                    tokio::select! {
                        _=axum::serve(listener,app)=>{},
                        _=end=>{}
                    }
                });
                // CLI 已离开，丢弃未完成的 HTTP 请求。仍在准备的启动请求会在登记时复核父运行。
                runtime.shutdown_timeout(Duration::from_millis(100));
            })
            .map_err(|_| unavailable())?;
        Ok(Guard {
            guide,
            close: Some(close),
            worker: Some(worker),
        })
    }
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})).into_response()
}

/// 已知工具的参数错误属于一次可纠正的调用。返回给当前 Agent，不中断连接，也不重放动作。
fn checked_args(
    name: &str,
    schema: &Value,
    raw: Option<&Value>,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut args = match raw {
        Some(Value::Object(map)) => map.clone(),
        None | Some(Value::Null) => Default::default(),
        _ => return Err("本次未执行。请将参数写成一个 JSON 对象。".into()),
    };
    // 有的模型会给私信附上另一套消息协议的空附件槽。非空附件不能悄悄丢弃。
    if name == "agent_send"
        && args
            .get("items")
            .is_some_and(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty))
    {
        args.remove("items");
    }
    // 部分 CLI 使用下划线风格。等待是只读操作，两个时长冲突时仍由模型更正。
    if name == "agent_wait"
        && let Some(ms) = args.remove("timeout_ms")
        && !ms.is_null()
    {
        if args
            .get("timeoutMs")
            .is_some_and(|v| !v.is_null() && v != &ms)
        {
            return Err("本次未等待。请只用 timeoutMs 指定毫秒，或省略时长。".into());
        }
        args.insert("timeoutMs".into(), ms);
    }
    // 旧会话仍可能沿用原来公布的保存参数。两种写法冲突时请求澄清，避免意外写入。
    if name == "project_preview"
        && let Some(save) = args.remove("save")
    {
        if args.get("deliverPng").is_some_and(|v| v != &save) {
            return Err(
                "本次未执行。普通预览省略保存参数，需交付 PNG 时只传 deliverPng=true。".into(),
            );
        }
        args.insert("deliverPng".into(), save);
    }
    let missing = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|key| args.get(*key).is_none_or(Value::is_null));
    let extra = args.keys().find(|key| {
        schema["additionalProperties"] == false && schema["properties"].get(*key).is_none()
    });
    let reason = if let Some(key) = missing {
        format!("缺少必填参数 {key}")
    } else if let Some(key) = extra {
        if key.len() <= 36 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            format!("不支持参数 {key}")
        } else {
            "包含未声明的参数".to_owned()
        }
    } else {
        return Ok(args);
    };
    let hint = match name {
        "agent_send" => {
            r#"私信只传 {"agent":"成员姓名或标识","message":"消息正文"}。请删除其他字段后重试。"#
                .to_owned()
        }
        "agent_wait" => {
            r#"等待其余全员只传 {"all":true}，等指定成员用 {"agents":["成员名"]}。"#.to_owned()
        }
        "task_create" if missing == Some("mode") => team_tools::MODES.to_owned(),
        _ => {
            let keys = schema["properties"]
                .as_object()
                .into_iter()
                .flat_map(|v| v.keys())
                .cloned()
                .collect::<Vec<_>>();
            if keys.is_empty() {
                "无需参数，请传 {}。".into()
            } else {
                format!("可用字段为 {}。请修改后重试。", keys.join("、"))
            }
        }
    };
    Err(format!("本次未执行，{reason}。{hint}"))
}

fn tool_error(message: &str) -> Value {
    json!({"content":[{"type":"text","text":message}],"isError":true})
}

async fn receive(
    State(state): State<Arc<Runtime>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // 新版客户端可在认证前探测协议。公开的“方法不存在”响应不包含会话信息或工具目录。
    if body["method"] == "server/discover" && body["jsonrpc"] == "2.0" {
        return rpc_error(&body["id"], -32601, "请使用 initialize。");
    }
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some(state.authorization.as_str())
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if state.cancel.load(Ordering::Acquire) {
        return StatusCode::GONE.into_response();
    }
    if state.external_epoch.is_some()
        && state
            .service
            .with_store(|s| s.external_collaboration_epoch(state.external_epoch))
            .is_err()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let id = &body["id"];
    if body["jsonrpc"] != "2.0" || !body["method"].is_string() {
        return rpc_error(&Value::Null, -32600, "MCP 请求格式无效。");
    }
    if body.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let params = &body["params"];
    let result = match body["method"].as_str().unwrap_or_default() {
        "initialize" => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|v| matches!(*v, "2025-03-26" | "2025-06-18" | "2025-11-25"))
                .unwrap_or("2025-11-25");
            json!({"protocolVersion":version,"capabilities":{"tools":{}},
                "serverInfo":{"name":"hanaloom","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":state.catalog}),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return rpc_error(id, -32602, "缺少工具名。");
            };
            let Some(definition) = state.catalog.iter().find(|t| t["name"] == name) else {
                return rpc_error(id, -32602, "本轮没有此工具。");
            };
            match checked_args(name, &definition["inputSchema"], params.get("arguments")) {
                Err(message) => {
                    let step = ToolActivity {
                        call: uuid::Uuid::new_v4().to_string(),
                        phase: StepPhase::Failed,
                        label: format!("{name} 参数需修正"),
                        input: String::new(),
                        output: message.clone(),
                    };
                    let _ = state
                        .service
                        .with_store(|s| s.chat_activity(&state.run.id, &step));
                    (state.notify)(state.run.root_session());
                    tool_error(&message)
                }
                Ok(args) => match state.invoke(name, args).await {
                    Ok(blocks) => json!({"content":blocks,"isError":false}),
                    Err(e) => tool_error(&format!("{} · {}", e.code, e.message)),
                },
            }
        }
        _ => return rpc_error(id, -32601, "本机服务未提供此方法。"),
    };
    Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
}

fn peer_progress(data: &Value) -> String {
    if let Some(posts) = data["discussion"].as_array() {
        return format!("已收到 {} 条讨论发言，成员仍在进行中", posts.len());
    }
    if let Some(results) = data["results"].as_array() {
        let waiting = data["pending"].as_array().map_or(0, Vec::len);
        let complete = results
            .iter()
            .filter(|m| m["status"] == "completed" && m["output"].is_string())
            .count();
        let failed = results.len() - complete;
        return if failed > 0 {
            format!("已交付 {complete} 人 · {failed} 人未完成 · {waiting} 人进行中")
        } else if waiting > 0 {
            format!("已交付 {complete} 人 · {waiting} 人进行中")
        } else {
            format!("已收到 {complete} 人的交付")
        };
    }
    if data["timedOut"] == true {
        return "等待已超时".into();
    }
    if let Some(messages) = data["messages"].as_array() {
        return if messages.is_empty() {
            "收件箱暂无新消息".into()
        } else {
            format!("已收到 {} 条协作消息", messages.len())
        };
    }
    let name = data["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("协作者");
    let status = match data["status"].as_str() {
        Some("running") => "正在执行",
        Some("cancelling") => "正在取消",
        Some("cancelled") => "已取消",
        Some("completed") => "已完成",
        Some("failed") => "执行失败",
        Some("interrupted") => "执行中断",
        _ => "状态未知",
    };
    let mut progress = format!("{name}{status}");
    if data["partial"] == true {
        progress.push_str("，仅有部分输出");
    }
    if matches!(data["status"].as_str(), Some("failed" | "interrupted"))
        && let Some(detail) = data["detail"].as_str().filter(|s| !s.trim().is_empty())
    {
        progress.push_str(" · ");
        progress.push_str(detail);
    }
    progress
}

impl Runtime {
    /// 一次发言可以同时收取队友的回应。等待只读消息，绝不唤醒、重启或代替成员发言。
    async fn team_chat(&self, args: &serde_json::Map<String, Value>) -> Result<Value, AppError> {
        if self.run.independent {
            if !args.is_empty() {
                return Err(AppError::new(
                    "feedback_only",
                    "独立构思只能用 {} 查收用户补充。",
                ));
            }
            let after = self.read_to.load(Ordering::Acquire);
            let messages = self
                .service
                .with_store(|s| s.user_feedback(self.run.root_run(), after))?;
            if let Some(last) = messages.last() {
                self.read_to.fetch_max(last.sequence, Ordering::Release);
            }
            return Ok(json!({"messages":messages,"more":messages.len()==32}));
        }
        let number = |key: &str| {
            args.get(key)
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str()?.parse().ok())
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            AppError::new("team_chat_number", &format!("{key} 请填非负整数。"))
                        })
                })
                .transpose()
        };
        let after = number("after")?.unwrap_or_else(|| self.read_to.load(Ordering::Acquire));
        let seconds = number("waitSeconds")?.unwrap_or_default().min(120);
        let reply = number("replyTo")?;
        let peer = |key: &str| {
            args.get(key)
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            AppError::new("team_chat_target", "请填成员名或 agent 标识。")
                        })
                })
                .transpose()
        };
        let to = peer("to")?;
        let waiting_for = peer("waitFor")?
            .map(|target| {
                self.service
                    .with_store(|s| s.agent_target(&self.run.id, target))
            })
            .transpose()?;
        if waiting_for.as_ref().is_some_and(|a| a.id == self.run.id) {
            return Err(AppError::new(
                "team_chat_target",
                "等待对象需要是另一位队友。",
            ));
        }
        let mut roles = std::collections::BTreeMap::<String, String>::new();
        if let Some(raw) = args.get("roles").filter(|v| !v.is_null()) {
            let invalid = || {
                AppError::new(
                    "team_role",
                    "roles 应为成员姓名到分工的一组映射，例如 {\"成员 1\":\"视觉设计｜主画面\"}。",
                )
            };
            roles = match raw.as_str() {
                Some(encoded) => serde_json::from_str(encoded),
                None => serde_json::from_value(raw.clone()),
            }
            .map_err(|_| invalid())?;
            if roles.is_empty() || roles.len() > 400 {
                return Err(invalid());
            }
            for role in roles.values_mut() {
                *role = crate::chat::diagnostics::activity_text(role, &[&self.authorization]);
            }
        }
        let text = match args.get("message").filter(|v| !v.is_null()) {
            Some(v) => v
                .as_str()
                .ok_or_else(|| AppError::new("team_chat_text", "message 请传入发言正文。"))?,
            None => "",
        };
        let sent = if !text.trim().is_empty() || !roles.is_empty() {
            let text = crate::chat::diagnostics::activity_text(text, &[&self.authorization]);
            let sequence = self
                .service
                .with_store(|s| s.team_post_with_roles(&self.run.id, &text, reply, to, &roles))?;
            (self.notify)(self.run.root_session());
            self.service.team_changed(self.run.root_run());
            Some(sequence)
        } else if reply.is_some() || to.is_some() {
            return Err(AppError::new(
                "team_chat_text",
                "未发送。点名或引用回复请带上 message。只读新消息传 {}，等待指定成员请传 waitFor 和 waitSeconds。",
            ));
        } else {
            None
        };
        let root = self.run.root_run();
        let mut changes = self.service.team_changes(&self.run.id)?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds.into());
        let mut edge = None;
        loop {
            if self.cancel.load(Ordering::Acquire) {
                return Err(stopped());
            }
            let expired = tokio::time::Instant::now() >= deadline;
            // 制作成员可能正在等对方一句确认，而对方实际在等正式交付。
            // 在取存储锁前查询运行状态，避免与启动或唤醒时的锁顺序相反。
            let awaiting = if self.discussion {
                Vec::new()
            } else {
                self.service
                    .take_delivery_waiters(&self.run, waiting_for.as_ref().map(|t| t.id.as_str()))
            };
            let result = self.service.with_store(|s| {
                let messages = s.member_posts(&self.run, after)?;
                let inbox = s.agent_inbox(&self.run.id, self.inbox_to.load(Ordering::Acquire))?;
                let received = !inbox.is_empty() || messages.iter().any(|m| {
                    m.run_id != self.run.id && (m.run_id.is_empty() || m.plan.is_some() || waiting_for.as_ref().is_none_or(|t| t.id == m.run_id))
                });
                if !received
                    && awaiting.is_empty()
                    && !expired
                    && messages.len() < 32
                    && match &waiting_for {
                        Some(t) => s.chat_run(&t.id)?.is_some_and(|r| r.status == hanaloom_core::ChatStatus::Running),
                        None => s.team_has_peer(root, &self.run.id)?,
                    }
                {
                    return Ok(None);
                }
                let mut members = s.team_presence(root)?;
                if root != self.run.root_session() {
                    let shared = match s.chat_run(root)? {
                        Some(r) => s.team_member(&r)?,
                        None => false,
                    };
                    if !shared {
                        members.retain(|m| m.run_id != root);
                    }
                }
                let cursor = messages.last().map_or(after, |m| m.sequence);
                if !messages.is_empty() {
                    s.team_received(&self.run.id, &messages)?;
                    self.read_to.fetch_max(cursor, Ordering::Release);
                }
                if let Some(last) = inbox.last() {
                    self.inbox_to.fetch_max(last.sequence, Ordering::Release);
                }
                // 发布者已经知道自己刚写的正文，尤其是大团队的全员分工。只回传序号，
                // 不影响其他成员、显式回读、桌面历史或并发到达的消息。
                let more=messages.len()==32 || inbox.len()==20;
                let mut messages=messages;
                if let Some(sequence)=sent {
                    messages.retain(|m|m.sequence!=sequence);
                }
                let mut result = json!({"posted":sent,"messages":messages,"cursor":cursor,"inbox":inbox,"more":more,
                    "timedOut":seconds>0 && expired && !received && awaiting.is_empty()});
                if members.len()==1 && let Some(info)=super::peers::solo_roster(s,&self.run)? {
                    result["delivery"]=info;
                }
                if !awaiting.is_empty() {
                    let names: Vec<_> = members.iter().filter(|m| awaiting.contains(&m.run_id)).map(|m| &m.name).collect();
                    if !names.is_empty() {
                        result["waitingForYourResult"]=json!(names);
                        result["deliveryHint"]=json!("这些队友正在等你的最终答复。群聊或私信不会完成交付。若已完成且没有需确认的事项，可直接提交最终答复。");
                    }
                }
                if let Some(role)=s.team_role(&self.run)? {
                    result["yourRole"]=json!(role);
                }
                let review = if self.catalog.iter().any(|t|t["name"]=="team_plan") {
                    s.member_plan(&self.run)?
                } else {None};
                let mut recovery = Vec::new();
                for member in &members {
                    use hanaloom_core::ChatStatus;
                    let missing = member.status == ChatStatus::Completed && review.as_ref().is_some_and(|p|
                        p.members.iter().any(|v| v.run_id == member.run_id && !v.agreed && v.objection.is_none()));
                    if (missing || matches!(member.status,ChatStatus::Failed | ChatStatus::Interrupted))
                        && let Some(target) = s.chat_run(&member.run_id)? {
                        recovery.push(json!({"agent":member.agent,"name":member.name,"status":member.status,
                            "canWake":target.wake_available() || review.as_ref().is_some_and(|p|target.can_rejoin_review(p)),
                            "wakeCount":target.wake_count.unwrap_or_default(),"wakeLimit":hanaloom_core::MAX_AGENT_WAKES}));
                    }
                }
                if !recovery.is_empty() {
                    result["recovery"]=Value::Array(recovery);
                }
                result["members"]=json!(members);
                if let Some(plan) = review {
                    let hint=if !plan.unanimous && result.get("recovery").is_some() {
                        "请查看 recovery。对 canWake=true 的缺席队友，用 agent_wake 邀请其继续复核。不能代为表态。"
                    } else {
                        plan_hint(&plan, &self.run.id)
                    };
                    result["plan"] = json!({"id":plan.id,"unanimous":plan.unanimous,
                        "needsProposal":plan.text.is_none(),"agreed":plan.members.iter().filter(|m|m.agreed).count(),
                        "pending":plan.members.iter().filter(|m|!m.agreed && m.objection.is_none()).map(|m|&m.name).collect::<Vec<_>>(),
                        "objected":plan.members.iter().filter(|m|m.objection.is_some()).map(|m|&m.name).collect::<Vec<_>>(),
                        "total":plan.members.len(),"feedback":plan.feedback,"hint":hint});
                }
                Ok(Some(result))
            })?;
            if let Some(mut value) = result {
                self.service.recent_checks(&self.run, &mut value);
                (self.notify)(self.run.root_session());
                return Ok(value);
            }
            if edge.is_none() {
                // 消息等待允许双方同时使用，不属于等待对方进程结束的依赖关系。
                edge = Some(self.service.wait_edge(&self.run, &[], &self.notify)?);
            }
            let _ = tokio::time::timeout_at(deadline, changes.changed()).await;
        }
    }

    #[cfg(windows)]
    async fn sync_files(&self, outgoing: bool) -> Result<(), AppError> {
        if let Some(view) = self.workspace.clone() {
            let cancel = self.cancel.clone();
            tokio::task::spawn_blocking(move || view.sync(outgoing, &cancel))
                .await
                .map_err(|_| AppError::new("workspace_sync", "工作区同步中断。"))??;
        }
        Ok(())
    }

    async fn invoke(
        &self,
        name: &str,
        args: serde_json::Map<String, Value>,
    ) -> Result<Vec<Value>, AppError> {
        let publishing = name == "team_chat" && args.get("roles").is_some_and(|v| !v.is_null());
        let label = match name {
            "team_plan" => "正在审阅团队方案".into(),
            "team_chat" if self.run.independent => "正在查收用户补充".into(),
            "team_chat" if publishing => "正在公布成员分工".into(),
            "team_chat"
                if args
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty()) =>
            {
                "正在发送团队消息".into()
            }
            "team_chat" => "正在查看团队发言".into(),
            "agent_list" => "正在查看可用的 Agent".into(),
            "task_create" => "正在保存任务".into(),
            "team_save" => "正在创建团队".into(),
            "task_start" => "正在启动所选成员".into(),
            "project_create" => "正在创建项目".into(),
            "project_git" => "正在检查项目 Git 仓库".into(),
            "task_read" => "正在查看团队进度".into(),
            "agent_start" => "正在邀请协作者".into(),
            "agent_wake" => "正在唤醒队友".into(),
            "agent_send" => "正在发送消息".into(),
            "agent_read" if args.contains_key("agent") => "正在读取协作结果".into(),
            "agent_read" => "正在查看收件箱".into(),
            "agent_wait" if args.get("all").is_some_and(|v| v == true || v == "true") => {
                "正在等待其余成员交付".into()
            }
            "agent_wait" if args.contains_key("agents") => "正在等待指定成员交付".into(),
            "agent_wait" if args.contains_key("agent") => "正在等待协作者".into(),
            "agent_wait" => "正在等待消息".into(),
            "agent_stop" => "正在停止协作者".into(),
            _ => self.tools.call_label(name),
        };
        let safe =
            |text: &str| crate::chat::diagnostics::activity_text(text, &[&self.authorization]);
        let mut step = ToolActivity {
            call: uuid::Uuid::new_v4().to_string(),
            phase: StepPhase::Started,
            label,
            input: [
                "name", "title", "folder", "query", "entry", "action", "mode", "agent",
            ]
            .into_iter()
            .filter_map(|k| args.get(k).and_then(Value::as_str))
            .map(safe)
            .collect::<Vec<_>>()
            .join(" · "),
            output: String::new(),
        };
        if name == "agent_wait"
            && let Some(agents) = args.get("agents")
        {
            step.input = safe(&agents.to_string().chars().take(300).collect::<String>());
        }
        if name == "team_chat" && args.get("after").is_some_and(|v| v == 0 || v == "0") {
            step.input = "从头回看群聊".into();
        }
        self.service
            .with_store(|s| s.chat_activity(&self.run.id, &step))?;
        (self.notify)(self.run.root_session());
        let result = self.call(name, args).await;
        match &result {
            Ok(blocks) => {
                step.phase = StepPhase::Completed;
                let raw = blocks
                    .first()
                    .and_then(|b| b["text"].as_str())
                    .unwrap_or_default();
                let data = serde_json::from_str::<Value>(raw).unwrap_or_default();
                let members = data["members"].as_array();
                step.label = match name {
                    "team_plan" if data["unanimous"] == true => "团队已一致认可方案".into(),
                    "team_plan" => "已核对团队方案与意见".into(),
                    "team_chat" if self.run.independent => "已查收用户补充".into(),
                    "team_chat" if publishing && data["posted"].is_number() => {
                        "已公布成员分工".into()
                    }
                    "team_chat" if data["posted"].is_number() => "已在团队中发言".into(),
                    "team_chat" if data["waitingForYourResult"].is_array() => {
                        "队友正在等候交付".into()
                    }
                    "team_chat" if data["timedOut"] == true => "暂未收到新发言".into(),
                    "team_chat" => "已查看团队发言".into(),
                    "team_save" => {
                        format!("已创建团队 · {} 人，尚未启动", members.map_or(0, Vec::len))
                    }
                    "project_create" => "已创建项目".into(),
                    "project_git" if data["created"] == true => "已初始化本地 Git · main".into(),
                    "project_git" => "已沿用现有 Git 仓库".into(),
                    "task_create" => "已创建任务 · 待启动".into(),
                    "task_start" => format!(
                        "已发起任务 · 已选 {} 人",
                        data["members"].as_u64().unwrap_or_default()
                    ),
                    "task_read" => format!(
                        "已查看团队 · {} 人运行中",
                        data["active"].as_u64().unwrap_or_default()
                    ),
                    "agent_list" => "已查看团队成员".into(),
                    "agent_start" => "已邀请协作者".into(),
                    "agent_wake" => format!(
                        "已唤醒 {} · {}/{}",
                        data["name"].as_str().unwrap_or("队友"),
                        data["wakeCount"],
                        data["wakeLimit"]
                    ),
                    "agent_send" => "消息已送达".into(),
                    "agent_read" | "agent_wait" => peer_progress(&data),
                    _ => format!(
                        "{} · 已返回",
                        step.label.trim_start_matches("正在").trim_end_matches('…')
                    ),
                };
                step.output = safe(&match name {
                    "team_plan" => members
                        .into_iter()
                        .flatten()
                        .map(|m| {
                            let state = if m["agreed"] == true {
                                "认可"
                            } else {
                                m["objection"].as_str().unwrap_or("待表态")
                            };
                            format!("{} · {state}", m["name"].as_str().unwrap_or_default())
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                    "team_chat" | "agent_wait"
                        if name == "team_chat" || data["discussion"].is_array() =>
                    {
                        data.get("discussion")
                            .unwrap_or(&data["messages"])
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|m| {
                                Some(format!("{}  {}", m["name"].as_str()?, m["text"].as_str()?))
                            })
                            .collect::<Vec<_>>()
                            .join("\n\n")
                    }
                    "team_save" | "task_read" => members
                        .into_iter()
                        .flatten()
                        .map(|m| {
                            let name = m["name"].as_str().unwrap_or_default();
                            match m["message"].as_str() {
                                Some(detail) => format!("{name} · {detail}"),
                                None => name.to_owned(),
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                    "task_create" => format!(
                        "项目  {}\n任务  {}\n已选 {} 人",
                        data["project"].as_str().unwrap_or("未关联项目"),
                        data["title"].as_str().unwrap_or_default(),
                        data["startMembers"].as_array().map_or(0, Vec::len)
                    ),
                    "task_start" => format!(
                        "任务会话  {}",
                        data["sessionId"].as_str().unwrap_or_default()
                    ),
                    "project_create" => data["folder"].as_str().unwrap_or_default().into(),
                    "project_preview" => raw.to_owned(),
                    "agent_list" => data["agents"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a["name"].as_str())
                        .collect::<Vec<_>>()
                        .join(" · "),
                    "agent_wait" if data["results"].is_array() => data["results"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|m| {
                            format!(
                                "{}  {}",
                                m["name"].as_str().unwrap_or_default(),
                                m["output"]
                                    .as_str()
                                    .or_else(|| m["detail"].as_str())
                                    .unwrap_or_default()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                    "agent_read" | "agent_wait" => {
                        data["output"].as_str().unwrap_or_default().into()
                    }
                    _ => String::new(),
                });
            }
            Err(error) => {
                step.phase = StepPhase::Failed;
                step.label = match error.code.as_str() {
                    "agent_cycle" | "agent_waiting" => {
                        error.message.split('。').next().unwrap_or_default().into()
                    }
                    _ => format!("{}失败", step.label.trim_start_matches("正在")),
                };
                step.output = safe(&format!("{} · {}", error.code, error.message));
            }
        }
        // 工具可能已经写入文件或启动成员。记录失败时不将成功调用误报为失败。
        let _ = self
            .service
            .with_store(|s| s.chat_activity(&self.run.id, &step));
        (self.notify)(self.run.root_session());
        result
    }

    async fn call(
        &self,
        name: &str,
        mut args: serde_json::Map<String, Value>,
    ) -> Result<Vec<Value>, AppError> {
        let peer = name.starts_with("agent_");
        let plan = matches!(
            name,
            "task_create" | "team_save" | "task_start" | "project_create" | "project_git"
        );
        #[cfg(windows)]
        if (name == "team_chat" && args.contains_key("message"))
            || (name == "project_preview" && args.get("deliverPng") == Some(&Value::Bool(true)))
            || matches!(
                name,
                "agent_start" | "agent_send" | "agent_wake" | "project_create" | "task_start"
            )
        {
            self.sync_files(true).await?;
        }
        let reply = if name == "team_plan" {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let id = args
                .get("id")
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .or_else(|| v.as_str()?.parse().ok())
                        .ok_or_else(|| AppError::new("plan_id", "id 请使用 read 返回的数字。"))
                })
                .transpose()?;
            let text = crate::chat::diagnostics::activity_text(
                args.get("text").and_then(Value::as_str).unwrap_or_default(),
                &[&self.authorization],
            );
            let result = self
                .service
                .with_store(|s| s.plan_action(&self.run.id, action, id, &text))?;
            if action != "read" {
                self.service.team_changed(self.run.root_run());
            }
            (self.notify)(self.run.root_session());
            // 只有阅读操作需要整份正文。表态回执只返回当前版本和各人意见，避免重复传入长方案。
            let mut receipt = if action == "read" {
                self.feedback.acknowledge_plan(&result);
                json!(result)
            } else {
                json!({"id":result.id,"members":result.members,"unanimous":result.unanimous})
            };
            receipt["hint"] = json!(plan_hint(&result, &self.run.id));
            ToolReply {
                text: receipt.to_string(),
                frame: None,
            }
        } else if name == "team_chat" {
            let mut result = self.team_chat(&args).await?;
            self.feedback.acknowledge(&result);
            #[cfg(windows)]
            if let Err(error) = self.sync_files(false).await {
                result["fileSyncWarning"] = json!(error.message);
            }
            ToolReply {
                text: result.to_string(),
                frame: None,
            }
        } else if name == "task_read" {
            ToolReply {
                text: self.service.read_task(&self.run, &args).await?.to_string(),
                frame: None,
            }
        } else if plan {
            let service = self.service.clone();
            let grants = self.grants.clone();
            let run = self.run.clone();
            let notify = self.notify.clone();
            let action = name.to_owned();
            let result = tokio::task::spawn_blocking(move || {
                service.team_tool(&grants, &run, &action, Value::Object(args), notify)
            })
            .await
            .map_err(|_| AppError::new("plan_worker", "无法处理本次团队或项目操作。"))??;
            #[cfg(windows)]
            if name == "project_create" {
                self.sync_files(false).await?;
            }
            ToolReply {
                text: result.to_string(),
                frame: None,
            }
        } else if peer {
            let receive = matches!(name, "agent_read" | "agent_wait");
            if receive && args.get("after").is_none_or(Value::is_null) {
                args.insert("after".into(), json!(self.inbox_to.load(Ordering::Acquire)));
            }
            let data = self
                .service
                .peer_tool(
                    &self.run,
                    name,
                    args,
                    peers::Updates {
                        cursor: &self.read_to,
                        discussion: self.discussion,
                    },
                    self.cancel.clone(),
                    self.notify.clone(),
                )
                .await?;
            self.feedback.acknowledge(&data);
            if receive
                && let Some(last) = data
                    .get("inbox")
                    .or_else(|| data.get("messages"))
                    .and_then(Value::as_array)
                    .and_then(|items| items.last())
                    .and_then(|m| m["sequence"].as_u64())
                    .and_then(|n| u32::try_from(n).ok())
            {
                self.inbox_to.fetch_max(last, Ordering::Release);
            }
            #[cfg(windows)]
            if matches!(name, "agent_read" | "agent_wait") && data["timedOut"] != true {
                self.sync_files(false).await?;
            }
            if matches!(name, "agent_read" | "agent_wait") {
                let status = peer_progress(&data);
                self.service
                    .with_store(|s| s.chat_progress(&self.run.id, &status))?;
            }
            ToolReply {
                text: data.to_string(),
                frame: None,
            }
        } else {
            // 在受限工作副本内预览不等于交付，不能因此把整批中间文件发给队友。
            #[cfg(windows)]
            let working_copy = self.workspace.as_ref().map(|v| v.preview_dir());
            #[cfg(not(windows))]
            let working_copy = None;
            self.tools
                .call(
                    &self.service,
                    &self.run,
                    &self.cancel,
                    name,
                    args,
                    working_copy,
                )
                .await?
        };
        if self.cancel.load(Ordering::Acquire) {
            return Err(stopped());
        }
        let mut blocks = vec![json!({"type":"text","text":reply.text})];
        // 成员查名单、读取已交付结果或联调时可能没有进入群聊。沿用同一个游标，
        // 即使等待直接返回了交付，也能在原回执里看到新要求，不追加模型请求。
        if matches!(
            name,
            "project_preview" | "browser_page" | "agent_list" | "agent_read" | "agent_wait"
        ) && !self.discussion
            && let Ok(Some(update)) = self.service.with_store(|s| {
                peers::take_discussion(
                    s,
                    &self.run,
                    peers::Updates {
                        cursor: &self.read_to,
                        discussion: false,
                    },
                )
            })
        {
            self.feedback.acknowledge(&update);
            blocks.push(json!({"type":"text","text":update.to_string()}));
        }
        if let Some((observation, image)) = reply.frame {
            if let Some(observation) = observation {
                self.tools.validate_desktop_frame(&self.run, &observation)?;
            }
            blocks.push(
                json!({"type":"image","mimeType":image.mime,"data":STANDARD.encode(image.bytes)}),
            );
        }
        Ok(blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rework_gets_unread_posts_and_private_messages_and_can_review_history() {
        let (_tmp, service, sender, mut worker) = peers::tests::test_team();
        let runtime = |run: &ChatRun| {
            let cursors = service.message_cursors(run).unwrap();
            Runtime {
                service: service.clone(),
                run: run.clone(),
                notify: Arc::new(|_| {}),
                cancel: Arc::default(),
                authorization: "test".into(),
                external_epoch: None,
                tools: AvailableTools::load(&service, run, false, None, None, false).unwrap(),
                catalog: peers::catalog(false),
                discussion: false,
                read_to: cursors.public,
                inbox_to: cursors.private,
                feedback: Default::default(),
                grants: Arc::default(),
                #[cfg(windows)]
                workspace: None,
            }
        };
        let send = |text| {
            service
                .with_store(|s| {
                    s.team_post(&sender.id, text, None, Some("乙"))?;
                    s.agent_send(&sender.id, "乙", text)
                })
                .unwrap();
        };
        send("上次已读");
        let page = runtime(&worker)
            .team_chat(&Default::default())
            .await
            .unwrap();
        assert_eq!(page["messages"][0]["text"], "上次已读");
        assert_eq!(page["inbox"][0]["body"], "上次已读");
        send("尚未读过");
        {
            let mut jobs = service.jobs.lock().unwrap();
            jobs.remove(&worker.id);
            worker.wake_count = Some(1);
            super::super::ActiveChat::register(&mut jobs, &worker, Arc::default(), None, true);
        }
        let resumed = runtime(&worker);
        let page = resumed.team_chat(&Default::default()).await.unwrap();
        for (field, body) in [("messages", "text"), ("inbox", "body")] {
            assert_eq!(page[field].as_array().unwrap().len(), 1);
            assert_eq!(page[field][0][body], "尚未读过");
        }
        let again = resumed
            .team_chat(json!({"after":0}).as_object().unwrap())
            .await
            .unwrap();
        assert_eq!(again["messages"].as_array().unwrap().len(), 2);
        assert_eq!(again["inbox"], json!([]));
        let page = resumed.team_chat(&Default::default()).await.unwrap();
        assert_eq!(page["messages"], json!([]));
        let _edge = service
            .wait_edge(&sender, std::slice::from_ref(&worker.id), &resumed.notify)
            .unwrap();
        let error = resumed
            .invoke(
                "agent_wait",
                json!({"agent":"甲"}).as_object().unwrap().clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "agent_cycle");
        let rows = service
            .with_store(|s| s.run_activity(&worker.id, 0))
            .unwrap();
        let step = &rows.last().unwrap().step;
        assert!(step.label.contains("等待你的最终答复") && step.output.contains("agent_cycle"));
    }

    #[test]
    fn both_plan_modes_review_one_version_and_ideas_only_receive_user_feedback() {
        use hanaloom_core::TaskMode;
        let run = serde_json::from_value(json!({
            "id":"idea","sessionId":"idea","projectId":"project","runtimeVersion":"1",
            "member":{"id":"a","name":"甲","runtime":"codex","prompt":"",
                "reasoning":"officialDefault","permission":"readOnly"},
            "status":"running","message":""
        }))
        .unwrap();
        for mode in TaskMode::ALL {
            let tools = member_tools(Some(mode));
            let schema = tools.iter().find(|t| t["name"] == "team_plan");
            let text = guide(&run, &tools, &["乙".into()], Some(mode));
            match mode {
                TaskMode::DiscussPlan | TaskMode::DiscussThenBuild => {
                    assert_eq!(
                        schema.unwrap()["inputSchema"]["properties"]["action"]["enum"],
                        json!(["read", "propose", "agree", "object"])
                    );
                    assert!(text.contains("独立判断") && text.contains("\"action\":\"agree\""));
                    assert_eq!(text.contains("无需用户确认"), mode == TaskMode::DiscussPlan);
                }
                TaskMode::Brainstorm => {
                    assert_eq!(tools.len(), 1);
                    assert_eq!(tools[0]["name"], "team_chat");
                    assert!(text.contains("找灵感") && !text.contains('乙'));
                    for args in [
                        json!({"message":"想法"}),
                        json!({"roles":{"乙":"汇总"}}),
                        json!({"waitFor":"乙"}),
                    ] {
                        assert!(
                            checked_args("team_chat", &tools[0]["inputSchema"], Some(&args))
                                .is_err()
                        );
                    }
                }
                _ => assert!(schema.is_none()),
            }
        }
    }

    #[test]
    fn guide_does_not_assign_work_by_position_or_team_size() {
        let mut run: ChatRun = serde_json::from_value(json!({
            "id":"attempt","sessionId":"main","projectId":"project","runtimeVersion":"1",
            "member":{"id":"a","name":"甲","runtime":"codex","prompt":"个人约定",
                "reasoning":"officialDefault","permission":"workspace"},
            "status":"running","message":""
        }))
        .unwrap();
        let tools = peers::catalog(false);
        let team = vec!["乙".to_string(), "丙".to_string()];
        let first = guide(&run, &tools, &team, Some(hanaloom_core::TaskMode::Create));
        assert!(first.contains("无需再次查名单"));
        let alone = guide(&run, &tools, &[], Some(hanaloom_core::TaskMode::Create));
        assert!(!alone.contains("无需再次查名单"));
        assert!(alone.contains("agent_list"));
        assert!(tools.iter().any(|tool| tool["name"] == "agent_start"));
        run.peer = Some(
            serde_json::from_value(json!({
                "parentRun":"root","rootRun":"root","rootSession":"source","request":"任务"
            }))
            .unwrap(),
        );
        let peer = guide(&run, &tools, &team, Some(hanaloom_core::TaskMode::Create));
        assert_eq!(first, peer);
        let large = guide(
            &run,
            &tools,
            &vec!["乙".to_string(); 12],
            Some(hanaloom_core::TaskMode::Swarm),
        );
        for text in [first, large] {
            assert!(text.contains("team_chat") && text.contains("agent_wait"));
            for phrase in [
                "个人约定",
                "第一步",
                "主创",
                "复核人",
                "集成人",
                "等主持人",
                "并行制作",
                "等待共同约定",
            ] {
                assert!(!text.contains(phrase), "{phrase}");
            }
        }
    }

    #[test]
    fn waiting_accepts_a_single_cli_timeout_spelling_without_changing_the_target() {
        let tools = peers::catalog(false);
        let schema = &tools.iter().find(|d| d["name"] == "agent_wait").unwrap()["inputSchema"];
        let args = |value: Value| checked_args("agent_wait", schema, Some(&value));
        let canonical = json!({"agent":"集成","timeoutMs":0});
        assert_eq!(
            Value::Object(args(json!({"agent":"集成","timeout_ms":0})).unwrap()),
            canonical
        );
        assert!(args(json!({"all":true,"timeout_ms":100,"timeoutMs":0})).is_err());
        assert!(args(json!({"all":true,"timeout_ms":null})).is_ok());
    }

    #[test]
    fn legacy_preview_settings_cannot_override_a_conflicting_save_choice() {
        let schema = json!({"properties":{"deliverPng":{}},"additionalProperties":false});
        let args = |value: Value| checked_args("project_preview", &schema, Some(&value));
        assert!(args(json!({})).unwrap().is_empty());
        assert_eq!(args(json!({"save":true})).unwrap()["deliverPng"], true);
        assert!(args(json!({"save":true,"deliverPng":false})).is_err());
    }

    #[test]
    fn a_bad_private_message_is_correctable_without_replaying_or_dropping_content() {
        let tools = peers::catalog(false);
        let schema = &tools.iter().find(|d| d["name"] == "agent_send").unwrap()["inputSchema"];
        let correct = json!({"agent":"美术","message":"检查配色"});
        for empty in [Value::Null, json!([])] {
            let mut message = correct.clone();
            message["items"] = empty;
            assert_eq!(
                Value::Object(checked_args("agent_send", schema, Some(&message)).unwrap()),
                correct
            );
        }
        let mut wrong = correct.clone();
        wrong["items"] = json!(["不能丢弃的附件"]);
        let receipt = tool_error(&checked_args("agent_send", schema, Some(&wrong)).unwrap_err());
        assert_eq!(receipt["isError"], true);
        let text = receipt["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("items") && text.contains("message") && text.contains("未执行"));
        assert!(!text.contains("不能丢弃") && !text.contains("检查配色"));
        assert!(
            checked_args("agent_send", schema, Some(&json!({"message":"检查配色"})))
                .unwrap_err()
                .contains("agent")
        );
        assert!(checked_args("agent_send", schema, Some(&correct)).is_ok());
    }

    #[test]
    fn only_project_creators_choose_a_git_target() {
        let peer = git_tool(false);
        assert_eq!(peer["inputSchema"]["properties"], json!({}));
        assert_eq!(peer["inputSchema"]["required"], json!([]));
        assert_eq!(peer["inputSchema"]["additionalProperties"], false);
        assert_eq!(
            git_tool(true)["inputSchema"]["properties"]["projectId"]["type"],
            "string"
        );
    }

    #[test]
    fn peer_progress_distinguishes_results_from_inbox_and_timeout() {
        for (status, expected) in [
            ("running", "正在执行"),
            ("cancelling", "正在取消"),
            ("cancelled", "已取消"),
            ("interrupted", "执行中断"),
            ("completed", "已完成"),
        ] {
            assert_eq!(
                peer_progress(&json!({"status":status,"name":"美术"})),
                format!("美术{expected}")
            );
        }
        assert_eq!(
            peer_progress(&json!({"status":"failed","partial":true,"detail":"输出被截断"})),
            "协作者执行失败，仅有部分输出 · 输出被截断"
        );
        assert_eq!(
            peer_progress(&json!({"status":"running","timedOut":true})),
            "等待已超时"
        );
        assert_eq!(peer_progress(&json!({"messages":[]})), "收件箱暂无新消息");
        assert_eq!(
            peer_progress(&json!({"messages":[{"body":"消息内容"}]})),
            "已收到 1 条协作消息"
        );
    }
}
