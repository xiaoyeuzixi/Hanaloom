//! 单聊只能直接启动本轮创建且未经更改的任务。保存名单、保存任务和启动是三个独立操作。
use super::{ChatService, Notify, native_tools::tool};
use hanaloom_core::{
    AppError, ChatRun, Command, ExtensionFile, Mutation, PermissionMode, PromptMode, Session,
    SessionPrompts, Snapshot, Store, TaskMode, Team, TeamPrompt, WorkTask, extension_path_valid,
    new_task_folder, permits_child, validate_extension_files,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::PathBuf,
    sync::Mutex,
};
use uuid::Uuid;

/// 只保留本轮获准使用的内容指纹，团队与任务始终从应用数据库读取。
#[derive(Default)]
pub(super) struct Grants {
    approved: HashSet<[u8; 32]>,
    created_project: Option<String>,
    pending_team: Option<String>,
    #[cfg(test)]
    home: Option<PathBuf>,
}

fn fingerprint(value: impl Serialize) -> Result<[u8; 32], AppError> {
    Ok(Sha256::digest(serde_json::to_vec(&value).map_err(|_| invalid())?).into())
}

fn invalid() -> AppError {
    AppError::new(
        "team_arguments",
        "请使用本轮工具回执里的项目、团队和成员 ID，并检查人数及权限。",
    )
}

fn id() -> String {
    Uuid::new_v4().to_string()
}

pub(super) const MODES: &str = "按用户想得到的结果选择 mode。头脑风暴=brainstorm，各自独立构思，互不可见，不讨论、无主持人。讨论方案=discussPlan，比较取舍，全员认可同一版推荐方案即交付，无需用户确认，不制作。讨论后制作=discussThenBuild，先只读讨论，全员认可后等用户确认制作。团队创作=create，按要求协作交付。Agent 集群=swarm，批量并行工作。单 Agent=single，独立完成。";

pub(super) fn catalog(single: bool, writable: bool) -> Vec<Value> {
    let text = json!({"type":"string","maxLength":12000});
    let ids = json!({"type":"array","uniqueItems":true,"items":{"type":"string"}});
    let count = json!({"type":"integer","minimum":1,"maximum":400});
    let project = json!({"type":"string","description":"可省略。沿用团队或当前项目，也可用本轮 project_create 返回的 projectId。未关联时，创建任务会在用户的 Hanaloom/Projects 目录中新建独立项目。"});
    let mut tools = vec![
        tool(
            "team_save",
            "在 Hanaloom 创建可见团队。用 members 列出成员姓名和各自的 prompt 分工，或用 count 和 prefix 批量建组，两种方式任选其一。成员继承当前服务、模型、工具和权限。返回 teamId 和 members，不启动。",
            json!({"name":{"type":"string","minLength":1,"maxLength":80},"sharedPrompt":text,
                "projectId":project,"count":count,"prefix":{"type":"string"},
                "members":{"type":"array","minItems":1,"maxItems":400,"items":{"type":"object","additionalProperties":false,
                    "properties":{"name":{"type":"string"},"prefix":{"type":"string"},"count":count,
                        "prompt":text,"promptMode":{"enum":["inherit","append","replace"]},
                        "permission":{"enum":["readOnly","workspace","full"]}}}}}),
            &["name"],
        ),
        tool(
            "task_create",
            "创建 Hanaloom 任务。teamId 引用本轮 team_save 回执。目标二选一，useUserMessage=true 原样沿用本轮用户正文，或填写 goal。startAll=true 选全员，或用 startMembers 指定工作成员 ID，省略两者仅保存。10 人起仅限 swarm。host=true 额外加入一位主持人。返回 sessionId，尚未启动。",
            json!({"title":{"type":"string","minLength":1,"maxLength":120},"goal":{"type":"string","minLength":1,"maxLength":20000},
                "useUserMessage":{"type":"boolean","description":"仅当本轮原文就是完整任务时传 true 并省略 goal。不会转交历史、附件、提示词或后续消息。"},
                "teamId":{"type":"string"},"projectId":project,"startMembers":ids,"startAll":{"type":"boolean"},
                "host":{"type":"boolean","description":"额外加入一位只协调分工、处理冲突、汇总交付的 Agent，成员仍可直连。10 人起的集群默认开启。头脑风暴和单 Agent 不可开启。"},
                "prompts":{"type":"object","description":"临时 shared 或 members[成员ID]，各层可填 mode 为 inherit、append、replace 与 text"},
                "mode":{"type":"string","description":MODES,"enum":TaskMode::ALL}}),
            &["title", "mode"],
        ),
    ];
    if single {
        tools.push(tool("task_start", "开始本轮已保存的任务，包括讨论和头脑风暴。使用 task_create 的 sessionId。只启动已选成员。用户仅要求保存时不调用。",
            json!({"sessionId":{"type":"string"}}), &["sessionId"]));
        tools.push(tool("task_read", "查看本轮创建的任务、成员实际进度、公开回复和最近 32 条发言。传 after 从该群聊序号之后读取，0 从头读取。查询不会启动、重试或停止成员。",
            json!({"sessionId":{"type":"string"},"after":{"type":"integer","minimum":0},"waitSeconds":{"type":"integer","minimum":0,"description":"等待秒数，单次最多 40 秒，默认立即返回。"}}), &["sessionId"]));
    }
    if writable {
        tools.push(tool("project_create","可选。指定新项目的文件夹名称和初始文件。未关联时在用户的 Hanaloom/Projects 下创建，已关联时在当前项目下创建。返回 projectId，已有目录不会覆盖。",
            json!({"folder":{"type":"string","minLength":1},"files":{"type":"array","items":{"type":"object",
                "properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}}}), &["folder"]));
    }
    tools
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Batch {
    name: Option<String>,
    prefix: Option<String>,
    count: Option<usize>,
    prompt: Option<String>,
    prompt_mode: PromptMode,
    permission: Option<PermissionMode>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct TeamArgs {
    name: String,
    shared_prompt: String,
    project_id: Option<String>,
    members: Option<Vec<Batch>>,
    count: Option<usize>,
    prefix: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct TaskArgs {
    title: String,
    goal: Option<String>,
    use_user_message: bool,
    mode: TaskMode,
    project_id: Option<String>,
    team_id: Option<String>,
    start_members: Vec<String>,
    start_all: bool,
    host: Option<bool>,
    prompts: SessionPrompts,
}

fn build_roster(run: &ChatRun, args: TeamArgs, project_id: String) -> Result<Team, AppError> {
    let mut preset = TeamPrompt {
        shared: args.shared_prompt,
        ..Default::default()
    };
    let batches = match (args.members, args.count, args.prefix) {
        (Some(groups), None, None) if !groups.is_empty() => Some(groups),
        (None, Some(n), prefix) => Some(vec![Batch {
            count: Some(n),
            prefix,
            ..Default::default()
        }]),
        (None, None, None) => None,
        _ => return Err(invalid()),
    };
    let members = if let Some(batches) = batches {
        let mut members = Vec::new();
        let mut numbers = HashMap::<String, usize>::new();
        for batch in batches {
            let count = batch.count.unwrap_or(1);
            if count == 0 || count > usize::from(hanaloom_core::MAX_CONCURRENT_RUNS) - members.len()
            {
                return Err(invalid());
            }
            // Agent 只能复制自己的配置，其他成员的个人提示词不会进入新团队。
            let mut source = run.member.clone();
            if let Some(permission) = batch.permission {
                if !permits_child(&run.member.permission, &permission) {
                    return Err(invalid());
                }
                source.permission = permission;
            }
            if let Some(prompt) = batch.prompt {
                source.prompt = prompt;
            }
            let numbered = count > 1 || batch.prefix.is_some() || batch.name.is_none();
            let stem = batch
                .prefix
                .or(batch.name)
                .unwrap_or_else(|| source.name.clone());
            let stem = stem
                .trim()
                .chars()
                .take(if numbered { 36 } else { 40 })
                .collect::<String>();
            if stem.is_empty() {
                return Err(invalid());
            }
            for _ in 0..count {
                let mut member = source.clone();
                member.id = id();
                member.name = if numbered {
                    let n = numbers.entry(stem.clone()).or_default();
                    *n += 1;
                    format!("{stem} {n}")
                } else {
                    stem.clone()
                };
                preset.modes.insert(member.id.clone(), batch.prompt_mode);
                members.push(member);
            }
        }
        members
    } else {
        vec![run.member.clone()]
    };
    Ok(Team {
        id: id(),
        name: args.name,
        project_id,
        members,
        preset,
    })
}

impl Grants {
    /// 仅复用本次调用方刚保存、尚未建任务且未被人改动的名单。
    /// 重发或在末尾补人时保留原成员 ID，改分工、换人或缩减名单仍单独保存。
    fn resume_roster<'a>(&self, state: &'a Snapshot, team: &mut Team) -> Option<&'a Team> {
        let id = self.pending_team.as_ref()?;
        let old = state.teams.iter().find(|t| &t.id == id)?;
        if old.project_id != team.project_id
            || old.name != team.name.trim()
            || old.preset.shared != team.preset.shared
            || old.members.len() > team.members.len()
            || !self.approved.contains(&fingerprint(old).ok()?)
        {
            return None;
        }
        for (a, b) in old.members.iter().zip(&team.members) {
            let mut same_id = b.clone();
            same_id.id.clone_from(&a.id);
            if old.preset.modes.get(&a.id) != team.preset.modes.get(&b.id) || *a != same_id {
                return None;
            }
        }
        team.id.clone_from(id);
        for (a, b) in old.members.iter().zip(&mut team.members) {
            if let Some(mode) = team.preset.modes.remove(&b.id) {
                team.preset.modes.insert(a.id.clone(), mode);
            }
            b.id.clone_from(&a.id);
        }
        Some(old)
    }

    fn default_root(&self) -> Result<PathBuf, AppError> {
        #[cfg(test)]
        let home = self
            .home
            .clone()
            .map(Ok)
            .unwrap_or_else(crate::native::user_home)?;
        #[cfg(not(test))]
        let home = crate::native::user_home()?;
        hanaloom_core::default_projects_root(&home)
    }

    fn project(&self, run: &ChatRun, requested: Option<&str>) -> Result<String, AppError> {
        let project = requested
            .filter(|v| !v.is_empty())
            .or({
                if run.project_id.is_empty() {
                    self.created_project.as_deref()
                } else {
                    None
                }
            })
            .unwrap_or(&run.project_id);
        if project != run.project_id && !self.approved.contains(&fingerprint(project)?) {
            return Err(invalid());
        }
        Ok(project.to_owned())
    }

    fn git_root(&self, store: &Store, run: &ChatRun, args: &Value) -> Result<PathBuf, AppError> {
        let current = store.agent_target(&run.id, &run.session_id)?;
        if current.id != run.id || current.member.permission == PermissionMode::ReadOnly {
            return Err(AppError::new(
                "git_permission",
                "当前运行没有初始化项目 Git 的权限。",
            ));
        }
        let project_error = || {
            AppError::new(
                "git_project",
                "当前项目请传空对象 {}。仅创建新项目的会话可传本轮回执中的 projectId。",
            )
        };
        let requested = args
            .get("projectId")
            .filter(|v| !v.is_null())
            .map(|v| v.as_str().ok_or_else(project_error))
            .transpose()?;
        let project = self
            .project(&current, requested)
            .map_err(|_| project_error())?;
        let folder = store.project_folder(&project).map_err(|_| {
            AppError::new(
                "git_project",
                "请在实际项目中调用，或指定本轮新建项目的 projectId。临时目录不会初始化 Git。",
            )
        })?;
        if folder.canonicalize().ok().as_ref() != Some(&folder) {
            return Err(AppError::new(
                "git_project",
                "项目目录无法访问或已被重定向，未初始化 Git。",
            ));
        }
        Ok(folder)
    }

    fn save(
        &mut self,
        store: &mut Store,
        run: &ChatRun,
        name: &str,
        args: Value,
    ) -> Result<(Value, u32), AppError> {
        store.agent_target(&run.id, &run.session_id)?;
        let state = store.dispatch_snapshot()?;
        let expected_revision = state.revision;
        if name == "team_save" {
            let args: TeamArgs = serde_json::from_value(args).map_err(|_| invalid())?;
            let project = self.project(run, args.project_id.as_deref())?;
            let mut team = build_roster(run, args, project)?;
            let repeated = self
                .resume_roster(&state, &mut team)
                .is_some_and(|old| old.members.len() == team.members.len());
            let key = team.id.clone();
            let next = if repeated {
                state
            } else {
                store
                    .apply(Mutation {
                        expected_revision,
                        command: Command::SaveTeam { team },
                    })?
                    .into()
            };
            let team = next
                .teams
                .iter()
                .find(|t| t.id == key)
                .ok_or_else(invalid)?;
            self.approved.insert(fingerprint(team)?);
            self.pending_team = Some(key.clone());
            let members = team
                .members
                .iter()
                .map(|m| json!({"id":m.id,"name":m.name}))
                .collect::<Vec<_>>();
            return Ok((
                json!({"teamId":key,"name":team.name,"projectId":team.project_id,"status":"saved","members":members}),
                next.revision,
            ));
        }
        let args: TaskArgs = serde_json::from_value(args).map_err(|_| invalid())?;
        let goal = match (args.use_user_message, args.goal) {
            (true, None) => store.run_user_text(&run.id)?,
            (false, Some(text)) if !text.trim().is_empty() => text,
            _ => {
                return Err(AppError::new(
                    "task_goal",
                    "本次未创建任务。请填写 goal，或只传 useUserMessage=true 原样沿用本轮用户正文，二者选一。",
                ));
            }
        };
        let (mut members, preset, team_name, project) = if let Some(key) = args.team_id.as_deref() {
            let team = state.teams.iter().find(|t| t.id == key).ok_or_else(|| {
                AppError::new(
                    "team_missing",
                    "请填写 team_save 回执的 teamId，不要使用团队名称。",
                )
            })?;
            if !self.approved.contains(&fingerprint(team)?) {
                return Err(AppError::new(
                    "team_changed",
                    "团队不属于本轮或已被编辑，请使用本轮保存且未修改的团队。",
                ));
            }
            (
                team.members.clone(),
                team.preset.clone(),
                Some(team.name.clone()),
                Some(team.project_id.as_str()),
            )
        } else {
            (vec![run.member.clone()], TeamPrompt::default(), None, None)
        };
        let project_id = self.project(
            run,
            args.project_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(project),
        )?;
        let start_members = if args.start_all {
            if !args.start_members.is_empty() {
                return Err(AppError::new(
                    "invalid_selection",
                    "请在 startAll 和 startMembers 中只使用一种选人方式。",
                ));
            }
            members.iter().map(|m| m.id.clone()).collect()
        } else {
            args.start_members
        };
        let key = id();
        let session = Session {
            id: key.clone(),
            title: args.title,
            project_id,
            members: vec![members.remove(0)],
            archived: false,
        };
        let task = WorkTask {
            session_id: key.clone(),
            host_id: args
                .host
                .unwrap_or(
                    args.mode == TaskMode::Swarm
                        && start_members.len() >= 10
                        && members.len() + 1 < usize::from(hanaloom_core::MAX_CONCURRENT_RUNS),
                )
                .then(id),
            source: None,
            mode: args.mode,
            goal,
            team_name,
            collaborators: members,
            preset,
            prompts: args.prompts,
            start_members,
        };
        let folder =
            if session.project_id.is_empty() && run.member.permission != PermissionMode::ReadOnly {
                Some(new_task_folder(&self.default_root()?, &session.title)?)
            } else {
                None
            };
        let next = store.save_agent_task(
            &run.id,
            expected_revision,
            args.team_id.as_deref(),
            session,
            task,
            folder
                .as_deref()
                .and_then(|path| path.parent().map(|root| (root, path))),
        );
        if next.is_err()
            && let Some(path) = &folder
        {
            // 本次独占创建的空目录才可回收。若已有文件，保留用户的内容。
            let _ = fs::remove_dir(path);
        }
        let next = next?;
        if self.pending_team == args.team_id {
            self.pending_team = None;
        }
        if let Some(team) = next
            .teams
            .iter()
            .find(|t| Some(&t.id) == args.team_id.as_ref())
        {
            self.approved.insert(fingerprint(team)?);
        }
        let session = next
            .sessions
            .iter()
            .find(|s| s.id == key)
            .ok_or_else(invalid)?;
        let task = next
            .tasks
            .iter()
            .find(|t| t.session_id == key)
            .ok_or_else(invalid)?;
        self.approved.insert(fingerprint((session, task))?);
        self.approved.insert(fingerprint(&session.project_id)?);
        let project = next.projects.iter().find(|p| p.id == session.project_id);
        Ok((
            json!({"sessionId":key,"projectId":session.project_id,"project":project.map(|p| &p.name),"title":session.title,"mode":task.mode,"status":"pending","startMembers":task.start_members,"hostId":task.host_id}),
            next.revision,
        ))
    }

    fn verify_start(&self, state: &Snapshot, run: &ChatRun, key: &str) -> Result<(), AppError> {
        let session = state
            .sessions
            .iter()
            .find(|s| s.id == key)
            .ok_or_else(invalid)?;
        let task = state
            .tasks
            .iter()
            .find(|t| t.session_id == key)
            .ok_or_else(invalid)?;
        if run.peer.is_some()
            || state
                .tasks
                .iter()
                .any(|t| t.session_id == run.session_id && t.mode != TaskMode::Single)
            || !self.approved.contains(&fingerprint((session, task))?)
            || task.start_members.is_empty()
            || session
                .members
                .iter()
                .chain(&task.collaborators)
                .any(|m| !permits_child(&run.member.permission, &m.permission))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct InitialFile {
    path: String,
    content: String,
}
#[derive(Deserialize)]
struct ProjectArgs {
    folder: String,
    #[serde(default)]
    files: Vec<InitialFile>,
}

fn create_project(
    store: &mut Store,
    run: &ChatRun,
    args: ProjectArgs,
    grants: &Grants,
) -> Result<(hanaloom_core::Project, u32), AppError> {
    let current = store.agent_target(&run.id, &run.session_id)?;
    if current.member.permission == PermissionMode::ReadOnly
        || args.folder.contains('/')
        || !extension_path_valid(&args.folder)
    {
        return Err(invalid());
    }
    let state = store.dispatch_snapshot()?;
    let parent = if current.project_id.is_empty() {
        grants.default_root()?
    } else {
        PathBuf::from(
            &state
                .projects
                .iter()
                .find(|p| p.id == current.project_id)
                .ok_or_else(invalid)?
                .path,
        )
    };
    let files = args
        .files
        .into_iter()
        .map(|f| ExtensionFile {
            path: f.path,
            bytes: f.content.into_bytes(),
        })
        .collect::<Vec<_>>();
    validate_extension_files(&files)?;
    let root = parent.as_path();
    let target = root.join(&args.folder);
    let failed = |_| {
        AppError::new(
            "project_create",
            "无法建立子项目，请检查目录名、写入权限和同名文件。",
        )
    };
    if target.try_exists().map_err(failed)? || root.canonicalize().map_err(failed)? != root {
        return Err(AppError::new(
            "project_exists",
            "项目目录已存在或授权路径已变化，未写入文件。",
        ));
    }
    // 文件在本次独占的临时目录中准备完成后一起移入，绝不向已有项目追加或覆盖。
    let staging = tempfile::tempdir_in(root).map_err(failed)?;
    for file in files {
        let path = staging.path().join(file.path);
        fs::create_dir_all(path.parent().ok_or_else(invalid)?).map_err(failed)?;
        fs::File::create_new(&path)
            .and_then(|mut f| f.write_all(&file.bytes))
            .map_err(failed)?;
    }
    fs::rename(staging.path(), &target).map_err(failed)?;
    store.register_subproject(&run.id, &target, Some(root))
}

impl ChatService {
    /// 只观察当前调用方亲自创建的那次任务，不沿着会话读取后续的用户对话。
    pub(super) async fn read_task(
        &self,
        run: &ChatRun,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value, AppError> {
        let key = args
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::new("task_id", "请传入 task_create 返回的 sessionId。"))?;
        let seconds = args
            .get("waitSeconds")
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_str()?.parse().ok())
                    .ok_or_else(|| {
                        AppError::new(
                            "wait_seconds",
                            "waitSeconds 请填非负整数秒，省略时立即返回。",
                        )
                    })
            })
            .transpose()?
            .unwrap_or(0)
            .min(40);
        let read = || {
            self.with_store(|s| {
                s.agent_target(&run.id, &run.session_id)?;
                let state = s.dispatch_snapshot()?;
                if !state.tasks.iter().any(|task| {
                    task.session_id == key
                        && task
                            .source
                            .as_ref()
                            .is_some_and(|source| source.run_id == run.id)
                }) {
                    return Err(AppError::new(
                        "task_scope",
                        "只能查看本轮 task_create 返回的 sessionId。",
                    ));
                }
                // 发起 Agent 只获准查看它所创建的首轮，后续用户意见不转发给它。
                s.round_activity(key)
            })
        };
        let mut rows = read()?;
        if seconds > 0 && rows.iter().any(|m| m.status.active()) {
            let end = tokio::time::Instant::now() + std::time::Duration::from_secs(seconds);
            let mut caller = self.team_changes(&run.id)?;
            // 等一个尚在运行的成员退出后再看其余成员。群聊消息不触发全量查询，
            // 最后一个成员退出、用户停止或超时才重新读取交付与当前授权。
            while tokio::time::Instant::now() < end {
                let next = {
                    let jobs = self.jobs.lock().map_err(|_| super::jobs_error())?;
                    let source = jobs
                        .get(&run.id)
                        .ok_or_else(super::available_tools::stopped)?;
                    if source.cancel.load(std::sync::atomic::Ordering::Acquire) {
                        return Err(super::available_tools::stopped());
                    }
                    jobs.values()
                        .find(|j| j.root == key)
                        .map(|j| j.changes.subscribe())
                };
                let Some(mut member) = next else { break };
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep_until(end) => break,
                        _ = caller.changed() => break,
                        result = member.changed() => if result.is_err() {break},
                    }
                }
            }
            rows = read()?;
        }
        let active = rows.iter().filter(|m| m.status.active()).count();
        let status = if rows.is_empty() {
            "pending"
        } else if active > 0 {
            "running"
        } else {
            "finished"
        };
        let after = args
            .get("after")
            .filter(|v| !v.is_null())
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(invalid)
            })
            .transpose()?;
        let discussion = self.with_store(|s| s.team_page(key, after))?;
        let cursor = discussion.last().map(|post| post.sequence).or(after);
        Ok(
            json!({"sessionId":key,"status":status,"active":active,"members":rows,"discussion":discussion,"cursor":cursor}),
        )
    }

    pub(super) fn team_tool(
        &self,
        grants: &Mutex<Grants>,
        run: &ChatRun,
        name: &str,
        args: Value,
        notify: Notify,
    ) -> Result<Value, AppError> {
        let mut grants = grants.lock().map_err(|_| invalid())?;
        let (result, revision) = match name {
            "project_git" => {
                let root = self.with_store(|s| grants.git_root(s, run, &args))?;
                drop(grants);
                let git = hanaloom_core::git_work::workspace::ensure_project_git(&root)?;
                if git.created {
                    (self.workspace_changed)(run.root_session());
                }
                let mut result = json!(git);
                result["status"] = json!(if git.created {
                    "initialized"
                } else {
                    "existing"
                });
                if !git.has_commits {
                    result["hint"] = json!(
                        "空仓库已就绪，跳过 git log 和依赖 HEAD 的命令。可用 git status --short 核对自己的文件。"
                    );
                }
                return Ok(result);
            }
            "team_save" | "task_create" => self.with_store(|s| grants.save(s, run, name, args))?,
            "project_create" => {
                let args = serde_json::from_value(args).map_err(|_| invalid())?;
                let (project, revision) =
                    self.with_store(|s| create_project(s, run, args, &grants))?;
                grants.approved.insert(fingerprint(&project.id)?);
                grants.created_project = Some(project.id.clone());
                (
                    json!({"projectId":project.id,"folder":project.name,"status":"created"}),
                    revision,
                )
            }
            "task_start" => {
                let key = args["sessionId"].as_str().ok_or_else(invalid)?;
                let revision = self.with_store(|s| {
                    s.agent_target(&run.id, &run.session_id)?;
                    let state = s.dispatch_snapshot()?;
                    grants.verify_start(&state, run, key)?;
                    Ok(state.revision)
                })?;
                drop(grants);
                let epoch = self.caller_epoch(&run.id)?;
                let started = self.start_task_from(key, revision, epoch, Some(&run.id), notify)?;
                (
                    json!({"sessionId":key,"runId":started.run.id,"created":started.created,"status":"started","members":started.snapshot.tasks.iter().find(|t| t.session_id==key).map(|t|t.start_members.len())}),
                    started.snapshot.revision,
                )
            }
            _ => return Err(invalid()),
        };
        (self.state_changed)(revision);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hanaloom_core::{ChatStart, ChatStatus, Member, RunOrigin};
    use std::sync::Arc;

    fn setup() -> (tempfile::TempDir, Store, ChatRun) {
        configured(true, "workspace")
    }

    #[test]
    fn git_tool_cannot_choose_another_project_or_write_without_permission() {
        for (linked, permission) in [
            (true, "workspace"),
            (false, "workspace"),
            (true, "readOnly"),
        ] {
            let (dir, store, run) = configured(linked, permission);
            let grants = Grants::default();
            let target = grants.git_root(&store, &run, &json!({}));
            assert_eq!(target.is_ok(), linked && permission == "workspace");
            assert_eq!(
                grants
                    .git_root(&store, &run, &json!({"projectId":null}))
                    .is_ok(),
                target.is_ok()
            );
            if let Ok(path) = target {
                assert_eq!(path, dir.path().join("workspace").canonicalize().unwrap());
            }
            assert!(
                grants
                    .git_root(&store, &run, &json!({"projectId":"other"}))
                    .is_err()
            );
            assert!(!dir.path().join("workspace/.git").exists());
        }
    }

    fn configured(linked: bool, permission: &str) -> (tempfile::TempDir, Store, ChatRun) {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("workspace");
        fs::create_dir(&project).unwrap();
        let mut store = Store::open(&dir.path().join("test.db")).unwrap();
        let state = store
            .apply(Mutation {
                expected_revision: 0,
                command: Command::AddProject {
                    path: project.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let input: ChatStart = serde_json::from_value(json!({
            "requestId":id(), "expectedRevision":state.revision, "text":"建队，先保存", "imageIds":[],
            "session":{"id":id(),"title":"单聊","archived":false,"projectId":if linked {state.active_project_id.unwrap()} else {String::new()},
                "members":[{"id":id(),"name":"创作","runtime":"codex","prompt":"原始预设","mcpIds":[],
                    "reasoning":"officialDefault","permission":permission}]}
        })).unwrap();
        let run = store.begin_chat(input, "test".into()).unwrap().run;
        (dir, store, run)
    }

    #[test]
    fn task_goal_can_reuse_only_the_callers_current_user_message() {
        let (dir, mut store, run) = configured(false, "workspace");
        let mut grants = Grants {
            home: Some(dir.path().to_owned()),
            ..Default::default()
        };
        store.append_chat(&run.id, "回复不能进入目标").unwrap();
        let mut args = json!({"title":"单人创作","mode":"single","startAll":true});
        for extra in [
            json!({}),
            json!({"goal":"  "}),
            json!({"goal":"其他", "useUserMessage":true}),
        ] {
            let mut invalid = args.clone();
            invalid
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let error = grants
                .save(&mut store, &run, "task_create", invalid)
                .unwrap_err();
            assert_eq!(error.code, "task_goal");
        }
        assert!(!dir.path().join("Hanaloom/Projects").exists());
        args["useUserMessage"] = json!(true);
        let (saved, revision) = grants.save(&mut store, &run, "task_create", args).unwrap();
        let key = saved["sessionId"].as_str().unwrap();
        let (input, others, _) = store.task_input(key, revision).unwrap();
        assert_eq!(input.text, "建队，先保存");
        assert!(others.is_empty());
        assert!(store.run_user_text("missing").is_err());
    }

    #[test]
    fn unbound_team_tasks_get_private_folders_without_launch_or_reusing_an_active_project() {
        let (dir, mut store, run) = configured(false, "workspace");
        let mut grants = Grants {
            home: Some(dir.path().to_owned()),
            ..Default::default()
        };
        let parent = dir.path().join("Hanaloom/Projects");
        for (i, mode) in TaskMode::ALL.into_iter().enumerate() {
            let n = if mode == TaskMode::Single { 1 } else { 2 };
            let (team, _) = grants
                .save(
                    &mut store,
                    &run,
                    "team_save",
                    json!({"name":"测试团队","prefix":"创作","count":n}),
                )
                .unwrap();
            assert_eq!(team["projectId"], "");
            if i == 0 {
                assert!(!parent.exists());
            }
            let (saved,_) = grants.save(&mut store, &run,"task_create",json!({
                "title":"星空/旅行","mode":mode,"teamId":team["teamId"],"goal":"原始需求","startAll":true
            })).unwrap();
            let state = store.snapshot().unwrap();
            let key = saved["sessionId"].as_str().unwrap();
            let path = store
                .project_folder(saved["projectId"].as_str().unwrap())
                .unwrap();
            assert!(path.is_dir());
            assert_eq!(
                path.parent(),
                Some(parent.canonicalize().unwrap().as_path())
            );
            assert_eq!(state.projects.len(), i + 2);
            assert_eq!(state.teams.last().unwrap().project_id, saved["projectId"]);
            assert_eq!(state.tasks.last().unwrap().start_members.len(), n);
            assert_eq!(
                state.tasks.last().unwrap().source.as_ref().unwrap().run_id,
                run.id
            );
            assert_eq!(state.active_session_id.as_ref(), Some(&run.session_id));
            assert_eq!(state.sessions[0].project_id, "");
            grants.verify_start(&state, &run, key).unwrap();
            assert_eq!(store.active_work_count().unwrap(), 1);
            assert!(store.task_activity(key).unwrap().is_empty());
        }
    }

    #[test]
    fn unbound_project_is_explicit_or_atomic_and_read_only_never_writes() {
        for permission in ["workspace", "readOnly"] {
            let (dir, mut store, run) = configured(false, permission);
            let mut grants = Grants {
                home: Some(dir.path().to_owned()),
                ..Default::default()
            };
            let (team, _) = grants
                .save(
                    &mut store,
                    &run,
                    "team_save",
                    json!({"count":2,"name":"创作团队"}),
                )
                .unwrap();
            let parent = dir.path().join("Hanaloom/Projects");
            assert!(grants.save(&mut store,&run,"task_create",json!({"teamId":team["teamId"],"title":"失败不能留项目","goal":"测试","startMembers":["missing"]})).is_err());
            assert!(!parent.join("失败不能留项目").exists());
            assert_eq!(store.snapshot().unwrap().projects.len(), 1);
            let make = |folder: &str| ProjectArgs {
                folder: folder.into(),
                files: vec![],
            };
            assert!(create_project(&mut store, &run, make("../other"), &grants).is_err());
            let project = create_project(&mut store, &run, make("指定目录"), &grants);
            if permission == "readOnly" {
                assert!(project.is_err() && !parent.exists());
                continue;
            }
            let (project, _) = project.unwrap();
            grants.approved.insert(fingerprint(&project.id).unwrap());
            grants.created_project = Some(project.id.clone());
            let (saved,_) = grants.save(&mut store,&run,"task_create",json!({"teamId":team["teamId"],"title":"明确指定","goal":"测试","startAll":true})).unwrap();
            assert_eq!(saved["projectId"], project.id);
            assert_eq!(store.snapshot().unwrap().projects.len(), 2);
        }
    }

    #[test]
    fn save_one_hundred_then_start_only_two_and_stop_independently() {
        let (dir, mut store, run) = setup();
        let mut grants = Grants::default();
        let (result, _) = grants
            .save(
                &mut store,
                &run,
                "team_save",
                json!({
                    "name":"百人创意组","prefix":"创意","count":100,"sharedPrompt":"团队预设"
                }),
            )
            .unwrap();
        let people = result["members"].as_array().unwrap();
        assert_eq!(people.len(), 100);
        assert_eq!(people[99]["name"], "创意 100");
        assert_eq!(result["projectId"], run.project_id);
        assert_eq!(store.active_work_count().unwrap(), 1);
        assert!(store.task_runs().unwrap().is_empty());
        let (pending, revision) = grants.save(&mut store,&run,"task_create",json!({
            "teamId":result["teamId"],"mode":"brainstorm","title":"头脑风暴","goal":"原始目标",
            "startMembers":[people[72]["id"],people[26]["id"]]
        })).unwrap();
        assert_eq!(store.active_work_count().unwrap(), 1);
        let key = pending["sessionId"].as_str().unwrap();
        let state = store.snapshot().unwrap();
        assert_eq!(
            state.teams[0].members[0].permission,
            PermissionMode::Workspace
        );
        assert_eq!(state.teams[0].members[0].mcp_ids, Some(vec![]));
        assert_eq!(state.tasks[0].collaborators.len(), 99);
        grants.verify_start(&state, &run, key).unwrap();
        assert!(Grants::default().verify_start(&state, &run, key).is_err());
        store
            .finish_chat(&run.id, ChatStatus::Completed, "")
            .unwrap();
        assert_eq!(store.active_work_count().unwrap(), 0);
        let (input, others, mode) = store.task_input(key, revision).unwrap();
        assert_eq!(mode, TaskMode::Brainstorm);
        assert_eq!(input.session.members[0].name, "创意 73");
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].name, "创意 27");
        assert!(
            input
                .session
                .members
                .iter()
                .chain(&others)
                .all(|m| m.permission == PermissionMode::ReadOnly)
        );
        let root = store
            .start_run(
                input.clone(),
                "test".into(),
                None,
                RunOrigin::Task { epoch: None },
            )
            .unwrap();
        let child = |member: Member| ChatStart {
            session: Session {
                id: id(),
                members: vec![member],
                ..input.session.clone()
            },
            request_id: id(),
            expected_revision: root.snapshot.revision,
            ..input.clone()
        };
        let selected_origin = RunOrigin::Selected {
            task: key,
            round: key,
            epoch: None,
        };
        assert!(
            store
                .start_run(
                    child(state.tasks[0].collaborators[0].clone()),
                    "test".into(),
                    None,
                    selected_origin
                )
                .is_err()
        );
        let peer = store
            .start_run(
                child(others[0].clone()),
                "test".into(),
                None,
                selected_origin,
            )
            .unwrap()
            .run;
        assert!(
            store
                .start_run(
                    child(others[0].clone()),
                    "test".into(),
                    None,
                    selected_origin
                )
                .is_err()
        );
        assert_eq!(store.active_work_count().unwrap(), 2);
        assert_eq!(store.task_runs().unwrap()[0].agents, 2);
        let page = store.chat_page(key, None).unwrap();
        assert_eq!(page.entries[0].text, "原始目标");
        assert_eq!(page.peers[0].peer.as_ref().unwrap().request, "原始目标");
        let service = ChatService::new(Arc::new(Mutex::new(Ok(store))), dir.path().into());
        service.cancel(key).unwrap();
        service
            .with_store(|s| {
                s.finish_chat(key, ChatStatus::Cancelled, "")?;
                assert_eq!(s.task_runs()?[0].status, ChatStatus::Running);
                assert!(s.agent_runs(&peer.id).is_err());
                assert_eq!(s.task_activity(key)?.len(), 2);
                Ok(())
            })
            .unwrap();
        service.cancel_group(&peer.id).unwrap();
        service
            .with_store(|s| {
                assert_eq!(
                    s.chat_run(&peer.id)?.unwrap().status,
                    ChatStatus::Cancelling
                );
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn project_creation_cannot_escape_or_replace_files_and_does_not_change_focus() {
        let (dir, mut store, run) = setup();
        let make = |store: &mut Store, folder: &str, path: &str| {
            create_project(
                store,
                &run,
                ProjectArgs {
                    folder: folder.into(),
                    files: vec![InitialFile {
                        path: path.into(),
                        content: "初始文件".into(),
                    }],
                },
                &Grants::default(),
            )
        };
        for (folder, path) in [
            ("../other", "a"),
            ("NUL", "a"),
            ("demo", "../escape"),
            ("demo", "C:/other"),
            ("demo", "sub/CON.txt"),
        ] {
            assert!(make(&mut store, folder, path).is_err());
        }
        let (project, _) = make(&mut store, "demo", "src/文档.md").unwrap();
        let path = dir.path().join("workspace/demo/src/文档.md");
        assert_eq!(fs::read_to_string(&path).unwrap(), "初始文件");
        assert!(make(&mut store, "demo", "other").is_err());
        assert_eq!(
            store.snapshot().unwrap().active_project_id.as_deref(),
            Some(run.project_id.as_str())
        );
        let mut grants = Grants::default();
        let args = json!({"name":"文档组","count":2,"projectId":project.id});
        assert!(
            grants
                .save(&mut store, &run, "team_save", args.clone())
                .is_err()
        );
        grants.approved.insert(fingerprint(&project.id).unwrap());
        let (team, _) = grants.save(&mut store, &run, "team_save", args).unwrap();
        assert_eq!(team["projectId"], project.id);
        assert_eq!(fs::read_to_string(path).unwrap(), "初始文件");
        store
            .finish_chat(&run.id, ChatStatus::Completed, "")
            .unwrap();
        assert!(make(&mut store, "late", "a").is_err());
    }

    #[test]
    fn retrying_or_completing_an_unused_team_keeps_one_roster_and_stable_ids() {
        let (_dir, mut store, run) = setup();
        let mut grants = Grants::default();
        let first = json!({"name":"核对","members":[{"name":"甲","promptMode":"replace"}]});
        let both =
            json!({"name":"核对","members":[{"name":"甲","promptMode":"replace"},{"name":"乙"}]});
        let (one, rev) = grants
            .save(&mut store, &run, "team_save", first.clone())
            .unwrap();
        let repeated = grants
            .save(&mut store, &run, "team_save", first.clone())
            .unwrap();
        assert_eq!(repeated, (one.clone(), rev));
        let (two, _) = grants
            .save(&mut store, &run, "team_save", both.clone())
            .unwrap();
        assert_eq!(one["teamId"], two["teamId"]);
        assert_eq!(one["members"][0], two["members"][0]);
        let state = store.snapshot().unwrap();
        assert_eq!(state.teams.len(), 1);
        assert_eq!(state.teams[0].members.len(), 2);
        assert_eq!(
            state.teams[0].preset.modes[one["members"][0]["id"].as_str().unwrap()],
            PromptMode::Replace
        );
        grants.save(&mut store, &run, "task_create", json!({
            "teamId":two["teamId"],"title":"核对名单","mode":"create","goal":"测试","startAll":true
        })).unwrap();
        let (another, _) = grants.save(&mut store, &run, "team_save", both).unwrap();
        assert_ne!(another["teamId"], two["teamId"]);
        let (new_run, _) = Grants::default()
            .save(&mut store, &run, "team_save", first)
            .unwrap();
        assert_ne!(new_run["teamId"], one["teamId"]);
        assert_eq!(store.snapshot().unwrap().teams.len(), 3);
    }

    #[test]
    fn roster_retry_does_not_replace_user_edits_or_change_existing_members() {
        let (_dir, mut store, run) = setup();
        let mut grants = Grants::default();
        let a = json!({"name":"核对","members":[{"name":"甲"}]});
        let b = json!({"name":"核对","members":[{"name":"乙"}]});
        let (one, _) = grants.save(&mut store, &run, "team_save", a).unwrap();
        let (two, rev) = grants
            .save(&mut store, &run, "team_save", b.clone())
            .unwrap();
        assert_ne!(one["teamId"], two["teamId"]);
        let mut edited = store.snapshot().unwrap().teams[1].clone();
        edited.preset.shared = "由用户补充".into();
        store
            .apply(Mutation {
                expected_revision: rev,
                command: Command::SaveTeam {
                    team: edited.clone(),
                },
            })
            .unwrap();
        let (three, _) = grants.save(&mut store, &run, "team_save", b).unwrap();
        assert_ne!(two["teamId"], three["teamId"]);
        assert_eq!(store.snapshot().unwrap().teams[1], edited);
        assert_eq!(store.snapshot().unwrap().teams.len(), 3);
    }

    #[test]
    fn planning_rejects_escalation_empty_selection_and_cross_request_reuse() {
        let (_dir, mut store, run) = setup();
        let mut grants = Grants::default();
        for args in [
            json!({"count":401}),
            json!({"count":0}),
            json!({"members":[{"permission":"full"}]}),
            json!({"members":[{"count":390},{"count":20}]}),
            json!({"projectId":"another"}),
        ] {
            let mut args = args;
            args["name"] = json!("无效请求");
            assert!(grants.save(&mut store, &run, "team_save", args).is_err());
        }
        let (team,_) = grants.save(&mut store,&run,"team_save",json!({"name":"组合",
            "members":[{"name":"创作","prompt":"写作","promptMode":"replace"},{"count":2,"prefix":"审校","permission":"readOnly"}]})).unwrap();
        assert_eq!(team["members"].as_array().unwrap().len(), 3);
        let args = json!({"goal":"新任务","title":"新任务","teamId":team["teamId"]});
        assert!(
            Grants::default()
                .save(&mut store, &run, "task_create", args.clone())
                .is_err()
        );
        let (pending, revision) = grants.save(&mut store, &run, "task_create", args).unwrap();
        let key = pending["sessionId"].as_str().unwrap();
        assert_eq!(
            store.task_input(key, revision).unwrap_err().code,
            "invalid_selection"
        );
        assert!(
            grants
                .verify_start(&store.snapshot().unwrap(), &run, key)
                .is_err()
        );
        assert_eq!(store.active_work_count().unwrap(), 1);
        assert!(store.task_runs().unwrap().is_empty());
    }
}
