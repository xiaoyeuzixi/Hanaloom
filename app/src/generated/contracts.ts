// 由 Rust 契约生成，请运行 npm run types:generate，勿手动修改。

export type Theme = "light" | "dark" | "system";

export type Language = "system" | "zh-CN" | "en";

export type WindowCloseBehavior = "ask" | "exit" | "background";

export type DesktopTools = { hanaloomTools: boolean, builtinBrowser: boolean, browserControl: boolean, desktopControl: boolean, };

export type View = "chat" | "sessions" | "tasks" | "teams" | "overview";

export type SettingsTab = "models" | "accounts" | "runtimes" | "mcp" | "skill" | "controls" | "appearance";

export type NavigationOrigin = { view: View, sessionId: string | null, draftId: string | null, };

export type PermissionMode = "readOnly" | "workspace" | "full";

export type RuntimeKind = string;

export type ReasoningEffort = "officialDefault" | "toolDefault" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra" | "enabled" | "disabled";

export type ReasoningPreset = { id: string, models: Array<string>, protocols: Array<ApiProtocol>, efforts: Array<ReasoningEffort>, sourceUrl: string, checkedAt: string,
/**
 * 历史用量快照可能缺少发布日期，供新匹配使用的目录必须提供。
 */
releaseDate?: string, specUrl: string | null, officialHost: string | null, officialAliases: Array<string>, hints: Array<string>, contextWindow: number | null, contextLabel: string | null, contextCatalogUrl?: string, codexDefaultContext?: number, outputLimit: string | null, imageInput: boolean | null, defaultEffort: ReasoningEffort | null, };

export type PresetPackage = { schema: number, version: string, presets: Array<ReasoningPreset>, };

export type CatalogPreview = { version: string, digest: string, available: boolean, added: Array<string>, changed: Array<string>, removed: Array<string>, };

export type PresetOrigin = "manual" | "officialAlias" | "exact" | "prefixRule" | "normalized" | "baseModel" | "contextOnly" | "suggested" | "conflict" | "unknown" | "unavailable";

export type PresetMatch = { origin: PresetOrigin, presetId: string | null, candidates: Array<string>, };

export type ModelPresetMatch = { current: PresetMatch,
/**
 * 编辑已有绑定时，预览移除这条绑定及其前缀规则后的结果。
 */
automatic: PresetMatch | null, };

export type CapabilitySource = "user" | "provider" | "official" | "catalog";

export type RunModelPreset = { version: string, origin: PresetOrigin, definition: ReasoningPreset | null, candidates: Array<string>, contextWindow: number | null, contextSource: CapabilitySource | null, imageInput: boolean | null, imageSource: CapabilitySource | null, outputLimit: string | null, outputSource: CapabilitySource | null, };

export type MemberBinding = { "kind": "skill", id: string, };

export type ExtensionKind = "skill" | "mcp";

export type ExtensionEntry = { id: string, kind: ExtensionKind, name: string, description: string, version: string, sourceUrl?: string, fileCount: number, enabled: boolean, tools: Array<ExtensionTool>, };

export type LocalSkill = { id: string, name: string, path: string, source: string, issue: string | null, };

export type ExtensionTool = { name: string, description: string, readOnly: boolean, };

export type Member = {
/**
 * 旧配置沿用全局启用的服务。空名单明确关闭此成员的所有外部 MCP。
 */
mcpIds?: Array<string>, bindings: Array<MemberBinding>, id: string, name: string, runtime: RuntimeKind, prompt: string, reasoning: ReasoningEffort, permission: PermissionMode, model: ModelSelection | null, nativeModel: NativeModelSelection | null, };

export type PromptMode = "inherit" | "append" | "replace";

export type TeamPrompt = { shared: string,
/**
 * 成员正文只保存在 Member 上。
 */
modes: { [key in string]: PromptMode }, };

export type PromptLayer = { mode: PromptMode, text: string, };

export type SessionPrompts = { shared: PromptLayer, members: { [key in string]: PromptLayer }, };

export type Team = { id: string, name: string, members: Array<Member>, projectId: string, preset: TeamPrompt, };

export type TaskMode = "brainstorm" | "discussPlan" | "discussThenBuild" | "create" | "swarm" | "single";

export type TaskSource = { sessionId: string, runId: string, };

export type WorkTask = { sessionId: string,
/**
 * 主持人是名单里独立运行的普通 Agent，额外占一席。省略即由成员自主协作。
 */
hostId?: string,
/**
 * 仅用于从发起对话查看任务。工具授权独立校验，不信任界面提交的来源。
 */
source?: TaskSource, mode: TaskMode, goal: string, teamName: string | null, collaborators: Array<Member>,
/**
 * 明确选择的启动名单。空数组表示仅保存。
 */
startMembers: Array<string>, preset: TeamPrompt, prompts: SessionPrompts, };

export type TaskRun = { sessionId: string, runId: string, status: ChatStatus, agents: number, errors: number, };

export type PlanPosition = "waiting" | "agreed" | "objected";

export type TaskMemberActivity = { runId: string, role?: string, agent: string, memberId: string, name: string, runtime: string, status: ChatStatus, message: string, activity: string | null, reply: string | null, position?: PlanPosition, };

export type TaskResults = { plan: TeamPlan | null, replies: Array<ChatEntry>, };

export type Project = { id: string, name: string, path: string, };

export type DeletionEntry = { id: string, title: string, };

export type Session = { id: string, title: string, projectId: string, members: Array<Member>, archived: boolean, };

export type ValidationSession = { id: string, kind: string, title: string, source: string, parentSessionId: string | null, turns: number, };

export type ChatDraft = { id: string, projectId: string, };

export type Snapshot = { teams: Array<Team>, tasks: Array<WorkTask>, extensions: Array<ExtensionEntry>, revision: number, theme: Theme, language: Language, reducedMotion: boolean, windowCloseBehavior: WindowCloseBehavior, desktopTools: DesktopTools, maxConcurrentRuns: number, accounts: AccountSettings, search: SearchConnection | null, projects: Array<Project>, archivedProjects: Array<Project>, sessions: Array<Session>, activeProjectId: string | null, view: View, settingsTab: SettingsTab | null, activeSessionId: string | null, chatDraft: ChatDraft | null, providers: Array<Provider>, installations: Array<ToolInstallation>, localInstallations: Array<ToolInstallation>, toolOperations: Array<ToolOperation>, toolModels: Array<ToolModels>, modelSettings: Array<ModelSettings>, presetCatalog?: PresetPackage, previousCatalogVersion?: string, disabledRuntimes: Array<string>, toolUpdates: Array<ToolUpdate>, };

export type LoginProfile = { id: string, name: string, directory: string, };

export type AccountSettings = { disabled: Array<string>, profiles: Array<LoginProfile>, labels: { [key in string]: AccountLabel }, };

export type AccountLabel = { name: string, tags: Array<string>, };

export type QuotaState = "available" | "exhausted" | "signedOut" | "unknown" | "unsupported";

export type QuotaAmount = { label: string, remaining: string, unit: string, resetsAt: number | null, expiresAt: number | null, };

export type AccountQuota = { state: QuotaState, identity: string, loginKey: string | null, plan: string, amounts: Array<QuotaAmount>, models: Array<ModelEntry>, unavailableModels: Array<string>, checkedAt: number, observedAt: number | null, queryFailed: boolean,
/**
 * 运行被拒绝时仍保留最近的重查时刻，避免继续展示旧金额。
 */
recheckAt?: number, detail: string, };

export type AccountRow = { id: string, name: string, platform: string, canQuery: boolean, monitorOnly: boolean, presetMatches: { [key in string]: ModelPresetMatch }, quota: AccountQuota | null, };

export type Command = { "type": "saveTeam", team: Team, } | { "type": "deleteTeam", teamId: string, } | { "type": "saveTask", session: Session, task: WorkTask, } | { "type": "confirmProduction", discussion: TaskSource, proposal: number, session: Session, task: WorkTask, } | { "type": "setSearchConnection", connection: SearchConnection | null, } | { "type": "addProject", path: string, } | { "type": "createProject", title: string, } | { "type": "setProjectArchived", projectId: string, archived: boolean, } | { "type": "deleteProject", projectId: string, confirmed: boolean, } | { "type": "setSessionArchived", sessionId: string, archived: boolean, } | { "type": "renameSession", sessionId: string, title: string, } | { "type": "deleteSession", sessionId: string, confirmedSessions: Array<string>, } | { "type": "setTheme", theme: Theme, } | { "type": "setLanguage", language: Language, } | { "type": "setReducedMotion", enabled: boolean, } | { "type": "setWindowCloseBehavior", behavior: WindowCloseBehavior, } | { "type": "setDesktopTools", settings: DesktopTools, } | { "type": "setMaxConcurrentRuns", limit: number, } | { "type": "setAccountLabel", id: string, label: AccountLabel, } | { "type": "setAccountEnabled", id: string, enabled: boolean, } | { "type": "saveLoginProfile", profile: LoginProfile, } | { "type": "removeLoginProfile", id: string, } | { "type": "saveSession", session: Session, } | { "type": "selectProject", projectId: string, } | { "type": "navigate", view: View, } | { "type": "setSettingsTab", tab: SettingsTab | null, } | { "type": "openSession", sessionId: string, origin?: NavigationOrigin, } | { "type": "newChat", projectId: string | null, } | { "type": "setSessionProject", sessionId: string, projectId: string, } | { "type": "saveProvider", provider: Provider, runtimeIds: Array<string> | null, } | { "type": "removeProvider", providerId: string, } | { "type": "assignToolModels", assignment: ToolModels, } | { "type": "assignProviderTools", providerId: string, runtimeIds: Array<string>, } | { "type": "configureModel", settings: ModelSettings, } | { "type": "recordToolOperation", operation: ToolOperation, } | { "type": "activateTool", installation: ToolInstallation, } | { "type": "setToolEnabled", runtimeId: string, enabled: boolean, } | { "type": "recordToolUpdates", updates: Array<ToolUpdate>, } | { "type": "removeToolInstallation", runtimeId: string, };

export type Mutation = { expectedRevision: number, command: Command, };

export type AppError = { code: string, message: string, };

export type AppUpdateAction = { "action": "inspect" } | { "action": "check" } | { "action": "setAutomatic", enabled: boolean, } | { "action": "remindLater", operationId: string, } | { "action": "download", operationId: string, } | { "action": "cancel", operationId: string, } | { "action": "requestInstall", operationId: string, } | { "action": "install", operationId: string, };

export type AppUpdateStatus = "closed" | "idle" | "checking" | "current" | "available" | "downloading" | "ready" | "installing" | "failed";

export type AppUpdateSnapshot = { version: string, releasePage: string, status: AppUpdateStatus, automatic: boolean, checkedAt: number | null, operationId: string | null, updateVersion: string | null, notes: string | null, received: number, total: number | null, notify: boolean, installRequested: boolean, installedVersion: string | null, error: AppError | null,
/**
 * UI 只消费更晚的状态，避免进度消息与 IPC 回执到达顺序不同。
 */
sequence: number, };

export type RunCacheAction = "inspect" | "clean";

export type RunCacheResult = { bytes: number, profiles: number, retained: number, removedBytes: number, removed: number, errors: number, };

export type VoicePackAction = "inspect" | "download" | "cancel" | "remove";

export type VoicePackStatus = "checking" | "missing" | "downloading" | "installing" | "cancelling" | "ready" | "removing" | "failed";

export type VoicePackSnapshot = { revision: number, status: VoicePackStatus, received: number, total: number, error: AppError | null, };

export type DictationEvent = { "type": "listening", level: number, text: string | null, } | { "type": "finished", text: string | null, } | { "type": "failed", error: AppError, };

export type ChatStatus = "running" | "cancelling" | "completed" | "paused" | "cancelled" | "failed" | "interrupted";

export type ChatRole = "user" | "followup" | "assistant";

export type ChatEntry = { images: Array<ChatImage>, external: boolean, citations?: Array<WebSource>, paragraphRefs?: Array<string>, sequence: number, runId: string, role: ChatRole, text: string, };

export type DroppedAttachment = { preview: string | null, name: string, body: string, directory: boolean, reference: boolean, };

export type ChatImage = { id: string, name: string, };

export type SearchProvider = "mwmbl" | "searxng" | "deepseek";

export type SearchConnection = { id: string, provider: SearchProvider, endpoint: string, credentialId: string | null, verifiedAt: number | null, };

export type SearchEvidence = { queries: Array<string>, provider: SearchProvider, partial: boolean, fetchedAt: number, sources: Array<WebSource>, };

export type WebSource = { id: string, title: string, url: string, snippet: string, };

export type WebPage = { finalUrl: string, fetchedAt: number, sha256: string, truncated: boolean, paragraphs: Array<string>, };

export type ExternalMcpAccess = "off" | "readOnly" | "collaborate";

export type ChangeGroup = "staged" | "unstaged" | "untracked" | "conflict";

export type WorkspaceQuery = { "kind": "roots" } | { "kind": "directory", path: string, offset: number, } | { "kind": "file", path: string, } | { "kind": "turnChanges" } | { "kind": "turnFile", runId: string, path: string, source: boolean, } | { "kind": "changes", offset: number, } | { "kind": "diff", path: string, group: ChangeGroup, };

export type StudioChoice = { model: ModelSelection | null, nativeModel: NativeModelSelection | null, direction: string, };

export type StudioHunk = { start: number, end: number, before: string, after: string, };

export type StudioPick = { path: string, source: string, before: string | null, after: string | null, hunks: Array<StudioHunk>, };

export type StudioQuery = { "kind": "versions" } | { "kind": "decisions", overview: boolean | null, } | { "kind": "analysis", runId: string | null, } | { "kind": "history", before: number | null, } | { "kind": "replay", runId: string, after: number | null, } | { "kind": "compare", base: string, source: string, } | { "kind": "inspect", base: string, source: string, path: string, };

export type StudioAction = { "kind": "remember", id: string | null, draft: DecisionDraft, runId: string | null, } | { "kind": "acknowledge", id: string, observation: string, } | { "kind": "forget", id: string, } | { "kind": "revisit", id: string, text: string, requestId: string, } | { "kind": "parallel", goal: string, choices: Array<StudioChoice>, } | { "kind": "combine", title: string, base: string, stamp: string, picks: Array<StudioPick>, } | { "kind": "checkpoint", title: string, automatic: boolean | null, } | { "kind": "track", enabled: boolean, } | { "kind": "fork", title: string, source: string, } | { "kind": "restore", stamp: string, pick: StudioPick, };

export type StudioChange = { path: string, before: string | null, after: string | null, };

export type StudioFile = { before: string | null, after: string | null, leftImage: string | null, rightImage: string | null, hunks: Array<StudioHunk>, };

export type StudioVersion = { id: string, child: string | null, parent: string | null, kind: string, title: string, created: string, status: ChatStatus | null, error: string | null, runId: string | null, tokens: number | null, elapsedMs: number | null, partial: boolean, };

export type StudioResult = { "kind": "versions", versions: Array<StudioVersion>, } | { "kind": "decisions", decisions: Array<Decision>, watching: boolean, reminders: { [key in string]: number }, } | { "kind": "analysis", report: StudioAnalysis | null, } | { "kind": "history", runs: Array<StudioRun>, tracking: StudioTracking, next: number | null, } | { "kind": "replay", events: Array<StudioEvent>, next: number | null, } | { "kind": "compare", stamp: string, changes: Array<StudioChange>, } | { "kind": "inspect", file: StudioFile, };

export type StudioReceipt = { revision: number, sessions: Array<string>, failures: Array<string>, };

export type StudioEvent = { sequence: number, runId: string, at: string, member: string, kind: string, detail: string, };

export type StudioRun = { runId: string, title: string, model: string, status: ChatStatus, sequence: number, at: string | null, tokens: number | null, elapsedMs: number | null, partial: boolean, paths: Array<string>, };

export type StudioTracking = { enabled: boolean, error: string | null, };

export type DecisionRule = { "kind": "changed", path: string, } | { "kind": "present", path: string, } | { "kind": "contains", path: string, text: string, } | { "kind": "below", path: string, pointer: string, threshold: number, } | { "kind": "above", path: string, pointer: string, threshold: number, } | { "kind": "date", at: string, };

export type DecisionDraft = { choice: string, reason: string, alternative: string, rule: DecisionRule, };

export type DecisionState = "watching" | "triggered" | "acknowledged" | "unavailable";

export type Decision = { id: string, draft: DecisionDraft, updated: string, originalRun: string | null, state: DecisionState, observation: string | null, currentValue: number | null, issue: string | null, };

export type AnalysisMember = { runId: string, name: string, model: string | null, agreed: boolean, objected: boolean, status: ChatStatus, };

export type AnalysisSource = { kind: SourceKind, sequence: number, runId: string, proposal: number | null, text: string, citations: Array<WebSource>, };

export type SourceKind = "proposal" | "agreement" | "objection" | "post" | "reply";

export type Finding = { kind: FindingKind,
/**
 * 指向同一份报告的原文下标。消息序号和最终答复序号属于不同的序列。
 */
source: number, quote: string, };

export type FindingKind = "objection" | "earlierObjection" | "concern" | "evidence" | "condition" | "capacity" | "forecast" | "question" | "suggestion";

export type StudioAnalysis = { runId: string, proposal: number | null, unanimous: boolean, missing: number, members: Array<AnalysisMember>, sources: Array<AnalysisSource>, findings: Array<Finding>, omitted: boolean, };

export type WorkspaceEntry = { name: string, directory: boolean, linked: boolean, };

export type WorkspaceRoot = { id: string, name: string, };

export type WorkspaceChange = { path: string, previousPath: string | null, group: ChangeGroup, status: string, };

export type TurnFile = { runId: string, path: string, member: string, added: number, removed: number, undone: boolean, created: boolean, sourceRun?: string, image: boolean, };

export type WorkspaceAction = { "kind": "reveal", root: string | null, path: string, } | { "kind": "initialize", branch: string, } | { "kind": "createBranch", branch: string, } | { "kind": "undoFile", runId: string, path: string, } | { "kind": "undoTurn", runId: string, };

export type WorkspaceResult = { "kind": "roots", roots: Array<WorkspaceRoot>, } | { "kind": "directory", entries: Array<WorkspaceEntry>, more: boolean, } | { "kind": "changes", git: boolean, branch: string | null, changes: Array<WorkspaceChange>, more: boolean, } | { "kind": "turnChanges", files: Array<TurnFile>, } | { "kind": "preview", text: string | null, truncated: boolean, } | { "kind": "image", url: string, };

export type BrowserKind = "builtin" | "edge" | "chrome";

export type BrowserCommand = { "kind": "state" } | { "kind": "open", url: string, } | { "kind": "newTab" } | { "kind": "selectTab", id: string, } | { "kind": "closeTab", id: string, } | { "kind": "back" } | { "kind": "forward" } | { "kind": "reload" } | { "kind": "close" } | { "kind": "giveControl" } | { "kind": "takeControl" };

export type BrowserPage = { targetId: string, tabs: Array<BrowserTab>, url: string, title: string, canBack: boolean, canForward: boolean, agentEnabled: boolean, member: string | null, };

export type BrowserTab = { id: string, title: string, url: string, };

export type BrowserBounds = { x: number, y: number, width: number, height: number, };

export type BrowserControlCommand = { "kind": "state" } | { "kind": "giveControl" } | { "kind": "takeControl" } | { "kind": "stop" } | { "kind": "stopTaskPage", runId: string, };

export type BrowserControlState = { sessionId: string, target: BrowserTarget | null, taskPages: Array<TaskBrowserTarget>, };

export type TaskBrowserTarget = { runId: string, number: number, member: string, kind: BrowserKind, title: string, url: string, connecting: boolean, };

export type BrowserTarget = { id: string, kind: BrowserKind, title: string, connected: boolean, connecting: boolean, revision: string | null, member: string | null, };

export type DesktopWindow = { id: string, title: string, application: string, };

export type DesktopCommand = { "kind": "state" } | { "kind": "select", id: string, } | { "kind": "giveControl" } | { "kind": "takeControl" } | { "kind": "focus" } | { "kind": "stop" };

export type DesktopTarget = { window: DesktopWindow, revision: string, agentEnabled: boolean, member: string | null, busy: boolean, connected: boolean, lastAction: string | null, };

export type DesktopState = { sessionId: string, target: DesktopTarget | null, prepared: boolean, };

export type ControlSurface = "browser" | "desktop";

export type ControlOutcome = "unconfirmed" | "completed" | "rejected";

export type ControlReceipt = { sequence: number, recordedAt: string, surface: ControlSurface, action: string, operator: string, outcome: ControlOutcome, };

export type ControlHistoryPage = { receipts: Array<ControlReceipt>, nextBefore: number | null, };

export type AgentLink = {
/**
 * 仅实际邀请才有调用方。手选成员平级。
 */
parentRun: string | null, rootRun: string, rootSession: string,
/**
 * 聊天中只显示请求的首行。完整输入留在独立上下文中。
 */
request: string, };

export type TeamPost = { plan?: string, sequence: number, runId: string, name: string, at: string, text: string, replyTo: number | null, to: string | null, };

export type PlanMember = { runId: string, name: string,
/**
 * 记录人持有正文，其他人须实际通过工具收到过同一版本。
 */
read: boolean, agreed: boolean, objection: string | null, };

export type TeamPlan = {
/**
 * 推荐方案达成共识即交付，不能进入制作。
 */
advisory: boolean,
/**
 * 最近方案或用户意见的消息序号。修订时必须引用它，防止覆盖刚收到的意见。
 */
id: number | null, text: string | null, feedback: string | null, members: Array<PlanMember>, unanimous: boolean, };

export type AgentSignalKind = "start" | "wake" | "message" | "result";

export type AgentSignal = { sequence: number, sourceRun: string, targetRun: string, kind: AgentSignalKind, at: string,
/**
 * 仅公开群聊有对应的消息与摘要。私信和旧记录不根据时间推测内容。
 */
post: number | null, preview: string | null, };

export type AgentWait = { runId: string,
/**
 * 空目标代表等待自己的收件箱。
 */
targetRun: string | null, };

export type AgentFlow = { signals: Array<AgentSignal>, waiting: Array<AgentWait>,
/**
 * 按运行标识展示群里最新公布的分工。不会更改成员身份、提示词或运行状态。
 */
roles: { [key in string]: string }, more: boolean, };

export type ChatRun = { retryOf?: string, images: Array<ChatImage>, research?: SearchEvidence, peer?: AgentLink,
/**
 * 仅新启动的团队续聊具有此标记，不能把旧版主成员的单独对话公开给队友。
 */
teamContinuation?: boolean, id: string, sessionId: string, member: Member, projectId: string, runtimeVersion: string, resolvedModel: UsageModel | null, browserRetryAtMs?: number,
/**
 * 同一任务成员的唤醒计数由所有队友共享，网络重连不占用它。
 */
wakeCount?: number,
/**
 * 讨论无法继续时保留原因。与用户手动停止分开，不能按网络故障唤醒。
 */
reviewPause?: string, status: ChatStatus, message: string, };

export type UsageModel = {
/**
 * 仅记录这次启动实际传给 CLI 的上下文窗口参数。
 */
cliContextWindow?: number, preset?: RunModelPreset, providerId: string, providerName: string, modelId: string, };

export type UsageTotals = { runs: number, reportedRuns: number, cacheRuns: number, input: number | null, output: number | null, total: number | null, cached: number | null, cacheInput: number | null, };

export type ModelUsage = { providerId: string | null, providerName: string | null, modelId: string | null, counts: UsageTotals, };

export type AgentUsage = { runtime: string, counts: UsageTotals, models: Array<ModelUsage>, };

export type RunUsagePoint = { sequence: number, runtime: string, total: number | null, };

export type UsageOverview = { counts: UsageTotals, agents: Array<AgentUsage>, recentRuns: Array<RunUsagePoint>, };

export type RequestUsage = { runId: string, counts: UsageTotals, active: boolean, startedAtMs: number | null, elapsedMs: number | null, partialTime: boolean, partialTokens: boolean, };

export type SessionUsage = { counts: UsageTotals, active: boolean, elapsedMs: number | null, partialTime: boolean, partialTokens: boolean, models: Array<ModelUsage>, requests: Array<RequestUsage>, };

export type ChatSupplement = { sequence: number, hostOnly: boolean, text: string, };

export type QueueAction = "enqueue" | "insert" | "send" | "remove";

export type QueuedMessage = { requestId: string, root: string, text: string, external: boolean, error: string | null, };

export type QueueEdit = { action: QueueAction, sessionId: string, root: string, requestId: string, text: string, };

export type ChatPage = { queued?: Array<QueuedMessage>, plan?: TeamPlan,
/**
 * 仅供会话所有者回看。按根运行归组，不把插话当成新的任务或覆盖原始输入。
 */
supplements?: { [key in string]: Array<ChatSupplement> }, entries: Array<ChatEntry>, runs: Array<ChatRun>, activeRun: ChatRun | null, nextCursor: number | null, peers: Array<ChatRun>, };

export type HistoryCursor = { position: number, };

export type HistoryQuery = { query: string, cursor: HistoryCursor | null, };

export type HistoryHit = { sessionId: string, sequence: number, speaker: string, runtime: string | null, leading: string, matched: string, trailing: string, };

export type HistoryResults = { hits: Array<HistoryHit>, nextCursor: HistoryCursor | null, };

export type DocumentSection = "summary" | "sources" | "deliveries";

export type DocumentPart = { kind: DocumentSection, label: string, markdown: string, };

export type ConversationDocument = { heading: string, parts: Array<DocumentPart>, };

export type ChatStart = {
/**
 * 显式重试使用新的请求号，原文和图片由存储层恢复。
 */
retryOf?: string, imageIds: Array<string>, requestId: string, expectedRevision: number, session: Session, text: string, };

export type ChatStarted = { snapshot: Snapshot, run: ChatRun, created: boolean, };

export type TraceKind = "started" | "progress" | "tool" | "activity" | "summary" | "finished";

export type StepPhase = "started" | "completed" | "failed" | "note";

export type ToolActivity = { call: string, phase: StepPhase, label: string, input: string, output: string, };

export type ActivityRow = { sequence: number, at: string, step: ToolActivity, };

export type RunTrace = { sequence: number, at: string, kind: TraceKind, detail: string, };

export type MemberInspection = { memberUsage: UsageTotals, runUsage: UsageTotals, run: ChatRun | null, role?: string, older: string | null, newer: string | null, trace: Array<RunTrace>, entries: Array<ChatEntry>, };

export type ApiProtocol = "openAiChat" | "openAiResponses" | "anthropic" | "gemini";

export type AuthKind = "apiKey" | "bearer";

export type CredentialRef = { "kind": "none" } | { "kind": "vault", id: string, } | { "kind": "native", id: string, };

export type ModelEntry = { id: string, name: string, source: string, capabilities: ModelCapabilities, };

export type ModelCapabilities = { contextWindow: number | null, maxOutputTokens: number | null, imageInput: boolean | null, reasoningEfforts: Array<ReasoningEffort>, };

export type Provider = { id: string, name: string, baseUrl: string, protocol: ApiProtocol, authKind: AuthKind, credential: CredentialRef, models: Array<ModelEntry>, source: string,
/**
 * 已完成一次工具目录读取；空目录也有效，重启后不重复探测。
 */
toolCatalogLoaded: boolean, };

export type ProviderReferenceKind = "session";

export type ProviderReferenceGroup = { kind: ProviderReferenceKind, total: number, names: Array<string>, };

export type ModelSelection = { providerId: string, modelId: string, };

export type ToolModels = { runtimeId: string, providerIds: Array<string>, };

export type ModelSettings = { presetId?: string, matchPrefixAliases?: boolean, providerId: string, modelId: string, contextWindow: number | null, imageInput: boolean | null, };

export type NativeModelSelection = { runtimeId: string, profileId: string, modelId: string, };

export type NativeProfile = { presetMatches: { [key in string]: ModelPresetMatch }, id: string, runtimeId: string, name: string, model: string | null, models: Array<ModelEntry>, protocol: ApiProtocol, importable: boolean, note: string, };

export type RuntimeEntry = { reasoningEfforts: Array<ReasoningEffort>, id: string, chatImages: boolean, projectPermissions: Array<PermissionMode>, name: string, installed: boolean, runnable: boolean, needsNode: boolean, usingSystem: boolean, sourceUrl: string, transport: string, note: string, installedVersion: string | null, latestVersion: string | null, installable: boolean, managed: boolean, };

export type IntegrationInventory = { runtimes: Array<RuntimeEntry>, profiles: Array<NativeProfile>, warnings: Array<string>, };

export type SaveProviderInput = { id: string, name: string, baseUrl: string, protocol: ApiProtocol, apiKey: string | null, noAuth: boolean, authKind: AuthKind,
/**
 * None 兼容旧调用并保留分配；空列表明确取消分配。
 */
runtimeIds: Array<string> | null,
/**
 * 本次选中的新型号和能力更新。省略时保留原目录。
 */
models: Array<ModelEntry>, };

export type ModelTestResult = { succeeded: boolean, elapsedMs: number, message: string, };

export type ToolInstallation = { runtimeId: string, version: string, root: string, entry: string, nodeBased: boolean, };

export type ToolOperationKind = "install" | "uninstall";

export type ToolOperation = { id: string, runtimeId: string, kind: ToolOperationKind | null, phase: string, message: string, errorCode: string | null, finished: boolean, };

export type ToolUpdateStatus = "available" | "incompatible" | "current" | "unknown" | "failed" | "unsupported";

export type ToolUpdate = { runtimeId: string, installedVersion: string | null, latestVersion: string | null,
/**
 * Unix 秒；检查失败也记录时间，但不能被解释为已是最新。
 */
checkedAt: number, status: ToolUpdateStatus, message: string, };

import catalog from "../../../catalog/model-presets.json" with { type: "json" };

export const presetVersion = catalog.version;
export const reasoningPresets = catalog.presets.map((preset) => ({
  contextLabel: null,
  defaultEffort: null,
  hints: [],
  imageInput: null,
  officialAliases: [],
  officialHost: null,
  outputLimit: null,
  specUrl: null,
  ...preset,
} as ReasoningPreset));
