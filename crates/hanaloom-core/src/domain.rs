use crate::{ExtensionEntry, MemberBinding};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    #[default]
    Light,
    Dark,
    System,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum Language {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum WindowCloseBehavior {
    #[default]
    Ask,
    Exit,
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopTools {
    #[serde(default = "extensions_enabled", alias = "lyraTools")]
    pub hanaloom_tools: bool,
    pub builtin_browser: bool,
    pub browser_control: bool,
    pub desktop_control: bool,
}

fn extensions_enabled() -> bool {
    true
}

impl Default for DesktopTools {
    fn default() -> Self {
        Self {
            hanaloom_tools: true,
            builtin_browser: true,
            browser_control: true,
            desktop_control: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum View {
    #[default]
    Chat,
    Sessions,
    Tasks,
    Teams,
    Overview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SettingsTab {
    Models,
    Accounts,
    Runtimes,
    Mcp,
    Skill,
    Controls,
    Appearance,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NavigationOrigin {
    pub view: View,
    pub session_id: Option<String>,
    pub draft_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    ReadOnly,
    Workspace,
    Full,
}

/// 一个适配器对应一种 CLI 接口。共用协议的发行版共用启动、事件和插件接入。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentAdapter {
    Native,
    Codex,
    Claude,
    Qwen,
    CodeBuddy,
    Pi,
    OpenCode,
    Copilot,
    Kimi,
    Cline,
    ZCode,
    Gemini,
}

pub fn agent_adapter(runtime: &str) -> Option<AgentAdapter> {
    use AgentAdapter::*;
    Some(match runtime {
        "codex" => Codex,
        "deepSeekHarness" => Native,
        "claudeCode" => Claude,
        "pi" => Pi,
        "geminiCli" => Gemini,
        "qwenCode" => Qwen,
        "zCode" => ZCode,
        "codeBuddy" => CodeBuddy,
        "openCode" => OpenCode,
        "kimiCode" => Kimi,
        "cline" => Cline,
        "copilotCli" => Copilot,
        _ => return None,
    })
}

/// 同一档位统一约束写入范围，CLI 保留原生的工具目录。
pub fn project_permissions(runtime: &str) -> &'static [PermissionMode] {
    use AgentAdapter::*;
    use PermissionMode::*;
    match agent_adapter(runtime) {
        None => &[],
        Some(_) if cfg!(windows) => &[ReadOnly, Workspace, Full],
        Some(Codex | Native) => &[ReadOnly, Workspace, Full],
        Some(Claude | Pi | Gemini | Qwen | ZCode | Copilot) => &[ReadOnly, Full],
        Some(CodeBuddy | OpenCode | Kimi | Cline) => &[Full],
    }
}

/// 未选择项目时，工作区档沿用工具的临时会话入口。
pub fn permits_project_mode(runtime: &str, mode: &PermissionMode, has_project: bool) -> bool {
    (!has_project && *mode == PermissionMode::Workspace && agent_adapter(runtime).is_some())
        || project_permissions(runtime).contains(mode)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct RuntimeKind(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ReasoningEffort {
    OfficialDefault,
    ToolDefault,
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
    Enabled,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    /// 旧配置沿用全局启用的服务。空名单明确关闭此成员的所有外部 MCP。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mcp_ids: Option<Vec<String>>,
    #[serde(default)]
    pub bindings: Vec<MemberBinding>,
    pub id: String,
    pub name: String,
    pub runtime: RuntimeKind,
    pub prompt: String,
    pub reasoning: ReasoningEffort,
    pub permission: PermissionMode,
    #[serde(default)]
    pub model: Option<crate::ModelSelection>,
    #[serde(default)]
    pub native_model: Option<crate::NativeModelSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ValidationSession {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub source: String,
    pub parent_session_id: Option<String>,
    pub turns: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub title: String,
    pub project_id: String,
    pub members: Vec<Member>,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChatDraft {
    pub id: String,
    pub project_id: String,
}

pub const MAX_CONCURRENT_RUNS: u16 = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16")]
pub struct RunLimit(u16);

impl Default for RunLimit {
    fn default() -> Self {
        Self(100)
    }
}

impl RunLimit {
    pub fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for RunLimit {
    type Error = AppError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        if (1..=MAX_CONCURRENT_RUNS).contains(&value) {
            Ok(Self(value))
        } else {
            Err(AppError::new(
                "invalid_concurrency",
                "同时运行的 Agent 数须在 1 到 400 之间。",
            ))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(default)]
    pub teams: Vec<crate::Team>,
    #[serde(default)]
    pub tasks: Vec<crate::WorkTask>,
    #[serde(default)]
    pub extensions: Vec<ExtensionEntry>,
    pub revision: u32,
    pub theme: Theme,
    #[serde(default)]
    pub language: Language,
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default)]
    pub window_close_behavior: WindowCloseBehavior,
    #[serde(default)]
    pub desktop_tools: DesktopTools,
    #[serde(default)]
    #[ts(as = "u16")]
    pub max_concurrent_runs: RunLimit,
    #[serde(default)]
    pub accounts: crate::AccountSettings,
    #[serde(default)]
    pub search: Option<crate::SearchConnection>,
    pub projects: Vec<Project>,
    #[serde(default)]
    pub archived_projects: Vec<Project>,
    #[serde(default)]
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub active_project_id: Option<String>,
    #[serde(default)]
    pub view: View,
    #[serde(default)]
    pub settings_tab: Option<SettingsTab>,
    #[serde(default)]
    pub active_session_id: Option<String>,
    #[serde(default)]
    pub chat_draft: Option<ChatDraft>,
    #[serde(default)]
    pub providers: Vec<crate::Provider>,
    #[serde(default)]
    pub installations: Vec<crate::ToolInstallation>,
    #[serde(default)]
    pub local_installations: Vec<crate::ToolInstallation>,
    #[serde(default)]
    pub tool_operations: Vec<crate::ToolOperation>,
    #[serde(default)]
    pub tool_models: Vec<crate::ToolModels>,
    #[serde(default)]
    pub model_settings: Vec<crate::ModelSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preset_catalog: Option<crate::PresetPackage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous_catalog_version: Option<String>,
    #[serde(default)]
    pub disabled_runtimes: Vec<String>,
    #[serde(default)]
    pub tool_updates: Vec<crate::ToolUpdate>,
}

impl Snapshot {
    /// 历史会话和配置可以保留已下线的工具，但不能再把它作为可用的模型分配返回。
    pub fn active_tool_models(&self) -> impl Iterator<Item = &crate::ToolModels> {
        self.tool_models
            .iter()
            .filter(|binding| agent_adapter(&binding.runtime_id).is_some())
    }

    pub(crate) fn navigate(&mut self, view: View) {
        self.view = view;
        self.settings_tab = None;
    }

    pub(crate) fn open_session(&mut self, id: String) {
        self.navigate(View::Chat);
        self.chat_draft = None;
        self.active_session_id = Some(id);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    SaveTeam {
        team: crate::Team,
    },
    DeleteTeam {
        team_id: String,
    },
    SaveTask {
        session: Session,
        task: crate::WorkTask,
    },
    /// 仅由用户在讨论结果上明确确认。来源与完成状态在保存事务内重新核对。
    ConfirmProduction {
        discussion: crate::TaskSource,
        proposal: u32,
        session: Session,
        task: crate::WorkTask,
    },
    SetSearchConnection {
        connection: Option<crate::SearchConnection>,
    },
    AddProject {
        path: String,
    },
    /// 默认目录由宿主决定。同名时另建目录，不接管现有文件。
    CreateProject {
        title: String,
    },
    SetProjectArchived {
        project_id: String,
        archived: bool,
    },
    DeleteProject {
        project_id: String,
        confirmed: bool,
    },
    SetSessionArchived {
        session_id: String,
        archived: bool,
    },
    RenameSession {
        session_id: String,
        title: String,
    },
    DeleteSession {
        session_id: String,
        confirmed_sessions: Vec<String>,
    },
    SetTheme {
        theme: Theme,
    },
    SetLanguage {
        language: Language,
    },
    SetReducedMotion {
        enabled: bool,
    },
    SetWindowCloseBehavior {
        behavior: WindowCloseBehavior,
    },
    SetDesktopTools {
        settings: DesktopTools,
    },
    SetMaxConcurrentRuns {
        limit: u16,
    },
    SetAccountLabel {
        id: String,
        label: crate::AccountLabel,
    },
    SetAccountEnabled {
        id: String,
        enabled: bool,
    },
    SaveLoginProfile {
        profile: crate::LoginProfile,
    },
    RemoveLoginProfile {
        id: String,
    },
    SaveSession {
        session: Session,
    },
    SelectProject {
        project_id: String,
    },
    Navigate {
        view: View,
    },
    SetSettingsTab {
        tab: Option<SettingsTab>,
    },
    OpenSession {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        origin: Option<NavigationOrigin>,
    },
    NewChat {
        #[serde(default)]
        project_id: Option<String>,
    },
    SetSessionProject {
        session_id: String,
        project_id: String,
    },
    SaveProvider {
        provider: crate::Provider,
        #[serde(default)]
        runtime_ids: Option<Vec<String>>,
    },
    RemoveProvider {
        provider_id: String,
    },
    AssignToolModels {
        assignment: crate::ToolModels,
    },
    AssignProviderTools {
        provider_id: String,
        runtime_ids: Vec<String>,
    },
    ConfigureModel {
        settings: crate::ModelSettings,
    },
    RecordToolOperation {
        operation: crate::ToolOperation,
    },
    ActivateTool {
        installation: crate::ToolInstallation,
    },
    SetToolEnabled {
        runtime_id: String,
        enabled: bool,
    },
    RecordToolUpdates {
        updates: Vec<crate::ToolUpdate>,
    },
    RemoveToolInstallation {
        runtime_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Mutation {
    pub expected_revision: u32,
    pub command: Command,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: String,
    pub message: String,
    #[serde(skip)]
    #[ts(skip)]
    pub retry_at_ms: Option<u64>,
}

impl AppError {
    /// 只标记模型连接故障，区分本地执行、用户停止和配额错误。
    pub fn model_connection_failed(&self) -> bool {
        matches!(
            self.code.as_str(),
            "network"
                | "network_connect"
                | "network_timeout"
                | "http_408"
                | "http_429"
                | "http_500"
                | "http_502"
                | "http_503"
                | "http_504"
                | "http_520"
                | "http_521"
                | "http_522"
                | "http_523"
                | "http_524"
                | "http_529"
                | "route_empty"
                | "route_incomplete"
                | "route_json"
        )
    }

    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.to_owned(),
            message: message.to_owned(),
            retry_at_ms: None,
        }
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for AppError {}

pub fn adapter_efforts(runtime: &str) -> &'static [ReasoningEffort] {
    use ReasoningEffort::*;
    match runtime {
        "codex" => &[None, Minimal, Low, Medium, High, Xhigh, Max],
        "deepSeekHarness" | "claudeCode" => &[Low, High, Max],
        "pi" | "copilotCli" => &[Low, High, Xhigh, Max],
        _ => &[],
    }
}

pub(crate) fn validate_members(members: &[Member], snapshot: &Snapshot) -> Result<(), AppError> {
    validate_member_edits(members, snapshot, None)
}

/// 编辑已保存会话时可保留失效配置。新选择和实际运行必须使用可用的服务与技能。
pub(crate) fn validate_member_edits(
    members: &[Member],
    snapshot: &Snapshot,
    previous: Option<&[Member]>,
) -> Result<(), AppError> {
    if members.len() != 1 {
        return Err(AppError::new(
            "invalid_members",
            "每条会话只绑定一个 Agent。",
        ));
    }
    for member in members {
        let existing = previous
            .and_then(|items| items.first())
            .filter(|old| old.id == member.id);
        // 工具下线后仍可改标题、归档。只有旧会话中完全未变的成员可以保留。
        if agent_adapter(&member.runtime.0).is_none() {
            if existing == Some(member) {
                continue;
            }
            return Err(AppError::new(
                "invalid_runtime",
                "请选择有效的 Agent 工具。",
            ));
        }
        if existing.is_none_or(|old| old.bindings != member.bindings) {
            crate::validate_bindings(snapshot, member)?;
        }
        if snapshot.disabled_runtimes.contains(&member.runtime.0) {
            return Err(AppError::new(
                "tool_disabled",
                "此 Agent 已停用，请先启用或选择其他工具。",
            ));
        }
        if let Some(selection) = &member.native_model
            && (member.model.is_some()
                || selection.runtime_id != member.runtime.0
                || selection.profile_id.is_empty()
                || selection.profile_id.len() > 200
                || selection.model_id.is_empty()
                || selection.model_id.len() > 512)
        {
            return Err(AppError::new(
                "invalid_native_model",
                "工具与原生模型配置不匹配，请重新选择。",
            ));
        }
        if uuid::Uuid::parse_str(&member.id).is_err() {
            return Err(AppError::new("invalid_member", "Agent 标识无效。"));
        }
        if member.name.trim().is_empty() || member.name.chars().count() > 40 {
            return Err(AppError::new(
                "invalid_member",
                "成员名称需要填写，最多 40 字。",
            ));
        }
        if member.prompt.chars().count() > 12_000 {
            return Err(AppError::new(
                "invalid_prompt",
                "单个成员的提示词最多 12,000 字。",
            ));
        }
        let Some(selection) = &member.model else {
            continue;
        };
        let Some(provider) = snapshot
            .providers
            .iter()
            .find(|p| p.id == selection.provider_id)
        else {
            if existing
                .is_some_and(|old| old.runtime == member.runtime && old.model == member.model)
            {
                continue;
            }
            return Err(AppError::new(
                "model_missing",
                &format!("「{}」的原模型服务已移除，请重新选择模型。", member.name),
            ));
        };
        if !crate::model_available(snapshot, &member.runtime.0, provider, &selection.model_id) {
            return Err(AppError::new(
                "model_missing",
                "所选模型未分配给此工具，请在设置中分配模型服务后重新选择。",
            ));
        }
        if !matches!(
            member.reasoning,
            ReasoningEffort::OfficialDefault | ReasoningEffort::ToolDefault
        ) && !snapshot.model_effort_allowed(provider, &selection.model_id, &member.reasoning)
        {
            return Err(AppError::new(
                "reasoning_unsupported",
                "所选模型不接受此思考档位，请重新选择。",
            ));
        }
    }
    Ok(())
}
