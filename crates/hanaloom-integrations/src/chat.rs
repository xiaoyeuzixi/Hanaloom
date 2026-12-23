use crate::run_cache::RunProfile;
use hanaloom_core::{
    ApiProtocol, AppError, Member, Provider, ReasoningEffort, Snapshot, ToolInstallation,
};
use serde_json::Value;
use std::{
    borrow::Cow,
    io::{BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
mod additional;
mod claude;
pub(crate) mod diagnostics;
mod events;
mod generic;
mod harness;
mod image_transfer;
mod images;
pub(crate) mod isolation;
mod kimi_usage;
mod meter;
mod native_tools;
mod permissions;
mod read_events;
mod router;
mod tool_progress;
mod updates;
pub(crate) use updates::UserUpdates;
mod wire;
mod wire_gemini;
mod wire_tools;

pub enum ChatOutput {
    Reply(String),
    Preview(String),
    EditedPath(String),
    Activity(&'static str),
    PublicSummary(String),
    Tool(String),
    Step(hanaloom_core::ToolActivity),
}

/// 运行准备只持有本次子进程配置。密钥不进入参数、配置文件、状态或错误。
pub struct PreparedChat {
    verify_on_start: Option<ToolInstallation>,
    workspace_sandbox: Option<hanaloom_core::PermissionMode>,
    #[cfg(windows)]
    workspace: Option<std::sync::Arc<crate::workspace_host::Workspace>>,
    command: Command,
    _profile: RunProfile,
    secret: Zeroizing<String>,
    tools_token: Zeroizing<String>,
    endpoint: String,
    pub version: String,
    format: events::Format,
    // 仅在本轮 MCP 目录确定后才能选择非交互讨论所需的原生权限参数。
    read_only_option: Option<(&'static str, &'static str)>,
    prompt_prefix: String,
    prompt_argument: Option<&'static str>,
    route: Option<router::Route>,
    meter: meter::Meter,
    pub resolved_model: hanaloom_core::UsageModel,
}

fn connection<'a>(
    snapshot: &'a Snapshot,
    member: &Member,
) -> Result<(Cow<'a, Provider>, String), AppError> {
    if let Some(model) = &member.model {
        let provider = crate::providers::find_ref(snapshot, &model.provider_id)?;
        if !hanaloom_core::model_available(snapshot, &member.runtime.0, provider, &model.model_id) {
            return Err(AppError::new(
                "model_unassigned",
                "此型号不在当前工具配置中，请重新选择，或在模型服务中分配给此工具。",
            ));
        }
        if !provider.models.iter().any(|m| m.id == model.model_id) {
            return Err(AppError::new(
                "model_missing",
                "所选模型已移除，请重新选择。",
            ));
        }
        return Ok((Cow::Borrowed(provider), model.model_id.clone()));
    }
    // 空选择代表尚未确定型号。不能在脚本、团队或聊天入口悄悄改用本机账号。
    let selected = member
        .native_model
        .as_ref()
        .ok_or_else(|| AppError::new("model_required", "请先为此 Agent 选择模型。"))?;
    let scan = crate::native::scan();
    let candidate = scan
        .profiles
        .into_iter()
        .find(|p| {
            p.public.runtime_id == member.runtime.0
                && p.public.importable
                && selected.profile_id == p.public.id
                && (p.models.contains(&selected.model_id)
                    || p.current_model.as_ref() == Some(&selected.model_id))
        })
        .ok_or_else(|| {
            AppError::new(
                "model_required",
                "请在模型选择中选择已配置的服务，或先在设置中添加模型。当前运行入口使用 API 配置。",
            )
        })?;
    let model = selected.model_id.clone();
    Ok((
        Cow::Owned(Provider {
            id: uuid::Uuid::new_v4().to_string(),
            name: candidate.public.name,
            base_url: crate::http::normalize_url(&candidate.base_url)?,
            protocol: candidate.public.protocol,
            auth_kind: candidate.auth_kind,
            credential: hanaloom_core::CredentialRef::Native {
                id: candidate.public.id,
            },
            models: candidate.public.models,
            source: "native".into(),
            tool_catalog_loaded: false,
        }),
        model,
    ))
}

fn resolved_model(
    snapshot: &Snapshot,
    provider: &Provider,
    model: &str,
) -> hanaloom_core::UsageModel {
    let provider_id = if provider.source == "native" {
        match &provider.credential {
            hanaloom_core::CredentialRef::Native { id } => id.clone(),
            _ => provider.id.clone(),
        }
    } else {
        provider.id.clone()
    };
    hanaloom_core::UsageModel {
        cli_context_window: None,
        preset: Some(snapshot.model_preset(provider, model)),
        provider_id,
        provider_name: provider.name.clone(),
        model_id: model.into(),
    }
}

fn config_string(value: &str) -> String {
    toml::Value::String(value.into()).to_string()
}

pub fn prepare(
    snapshot: &Snapshot,
    member: &Member,
    project_id: &str,
    directory: &Path,
) -> Result<PreparedChat, AppError> {
    let project = if project_id.is_empty() {
        None
    } else {
        Some(
            snapshot
                .projects
                .iter()
                .find(|p| p.id == project_id)
                .map(|p| Path::new(&p.path))
                .ok_or_else(|| AppError::new("project_missing", "项目不存在，请重新选择。"))?,
        )
    };
    prepare_runtime(snapshot, member, project, directory)
}

fn prepare_runtime(
    snapshot: &Snapshot,
    member: &Member,
    workdir: Option<&Path>,
    directory: &Path,
) -> Result<PreparedChat, AppError> {
    if snapshot.disabled_runtimes.contains(&member.runtime.0) {
        return Err(AppError::new(
            "tool_disabled",
            "此 Agent 已停用，请先启用或选择其他工具。",
        ));
    }
    if snapshot
        .tool_operations
        .iter()
        .any(|o| !o.finished && o.runtime_id == member.runtime.0)
    {
        return Err(AppError::new(
            "tool_busy",
            "此工具正在安装、更新或卸载，请等待完成。",
        ));
    }
    if !supports(&member.runtime.0) {
        return Err(AppError::new(
            "adapter_pending",
            "此工具尚未提供已适配的自定义模型执行入口。",
        ));
    }
    permissions::validate(&member.runtime.0, &member.permission, workdir.is_some())?;
    let installation = crate::tool_lifecycle::preferred_tool(snapshot, &member.runtime.0)
        .ok_or_else(|| {
            if snapshot
                .managed_tool(&member.runtime.0)
                .is_some_and(|tool| {
                    !hanaloom_core::adapter_accepts_version(&tool.runtime_id, &tool.version)
                })
            {
                AppError::new("cli_version", "当前 Agent 版本尚未适配，请安装兼容版本。")
            } else {
                AppError::new(
                    "install_required",
                    "请检测已有的 CLI 或通过应用安装兼容版本。",
                )
            }
        })?;
    if member.runtime.0 == "codex"
        && let Some(selected) = &member.native_model
        && selected.profile_id.starts_with("codex:login:")
    {
        let name = crate::accounts::label(snapshot, &selected.profile_id);
        return build(
            installation,
            member,
            hanaloom_core::UsageModel {
                cli_context_window: None,
                preset: Some(hanaloom_core::RunModelPreset::native(
                    snapshot,
                    &selected.model_id,
                    &ApiProtocol::OpenAiResponses,
                    None,
                )),
                provider_id: selected.profile_id.clone(),
                provider_name: name.into(),
                model_id: selected.model_id.clone(),
            },
            CodexAuth::Login(crate::accounts::login_home(snapshot, &selected.profile_id)?),
            snapshot.desktop_tools.browser_control,
            workdir,
            directory,
        );
    }
    let (provider, model) = connection(snapshot, member)?;
    let resolved = resolved_model(snapshot, &provider, &model);
    if member.runtime.0 == "deepSeekHarness" {
        return harness::build(
            installation,
            member,
            workdir,
            directory,
            &provider,
            resolved,
            snapshot.desktop_tools.browser_control,
        );
    }
    if member.runtime.0 != "codex" {
        return generic::build(
            installation,
            member,
            workdir,
            directory,
            &provider,
            resolved,
            snapshot.desktop_tools.browser_control,
        );
    }
    if !matches!(
        provider.protocol,
        ApiProtocol::OpenAiResponses | ApiProtocol::OpenAiChat
    ) {
        return Err(AppError::new(
            "protocol_unsupported",
            "Codex 执行入口需要 Responses 协议，请选择对应模型服务。",
        ));
    }
    // 纯文本也复用同协议流式转发，避免 CLI 直连时丢失网络阶段和空闲超时。
    let route = router::Route::start(
        &provider,
        &model,
        ApiProtocol::OpenAiResponses,
        member.reasoning == ReasoningEffort::Max,
    )?;
    let mut prepared = build(
        installation,
        member,
        resolved,
        CodexAuth::Api(&route),
        snapshot.desktop_tools.browser_control,
        workdir,
        directory,
    )?;
    if use_code_catalog(&provider.protocol, &member.permission) {
        // 兼容服务的型号不在 CLI 内置目录中时，默认可能只提供终端。显式声明原生编辑器，
        // 避免补丁经过 Windows 批处理入口丢失换行。实际写入和权限检查仍由 Codex 执行。
        let path = prepared._profile.path().join("code-tools.json");
        let catalog = code_catalog(&prepared.resolved_model);
        std::fs::write(&path, catalog.to_string())
            .map_err(|_| AppError::new("run_directory", "无法准备本次运行的代码工具配置。"))?;
        prepared.command.arg("-c").arg(format!(
            "model_catalog_json={}",
            config_string(&path.to_string_lossy())
        ));
    }
    prepared.route = Some(route);
    if let Some(context) = prepared
        .resolved_model
        .preset
        .as_ref()
        .and_then(|p| p.context_window)
    {
        prepared
            .command
            .arg("-c")
            .arg(format!("model_context_window={context}"));
        prepared.resolved_model.cli_context_window = Some(context);
    }
    Ok(prepared)
}

fn use_code_catalog(protocol: &ApiProtocol, permission: &hanaloom_core::PermissionMode) -> bool {
    cfg!(windows)
        && *protocol == ApiProtocol::OpenAiChat
        && permissions::sandbox_mode(permission) != "read-only"
}

fn code_catalog(model: &hanaloom_core::UsageModel) -> Value {
    // Codex 的自定义目录必须声明工具回执裁剪策略。沿用实际上下文，未知时覆盖
    // Hanaloom 可表示的所有上下文长度；此字段不会作为模型生成上限发送给服务。
    let tool_context = model
        .preset
        .as_ref()
        .and_then(|p| p.context_window)
        .unwrap_or(u32::MAX);
    let mut entry = serde_json::json!({
        "slug": model.model_id,
        "display_name": model.model_id,
        "description": "Hanaloom",
        "visibility": "list",
        "priority": 1,
        "supported_in_api": true,
        "supported_reasoning_levels": [],
        "default_reasoning_summary": "none",
        "support_verbosity": false,
        "shell_type": "unified_exec",
        "apply_patch_tool_type": "freeform",
        "base_instructions": "",
        "truncation_policy": {"mode": "tokens", "limit": tool_context},
        "experimental_supported_tools": []
    });
    if let Some(preset) = &model.preset {
        if let Some(context) = preset.context_window {
            entry["context_window"] = Value::from(context);
        }
        if let Some(images) = preset.image_input {
            entry["input_modalities"] = if images {
                serde_json::json!(["text", "image"])
            } else {
                serde_json::json!(["text"])
            };
        }
    }
    serde_json::json!({"models":[entry]})
}

enum CodexAuth<'a> {
    Api(&'a router::Route),
    Login(std::path::PathBuf),
}

fn build(
    installation: &ToolInstallation,
    member: &Member,
    resolved_model: hanaloom_core::UsageModel,
    auth: CodexAuth<'_>,
    network: bool,
    workdir: Option<&Path>,
    directory: &Path,
) -> Result<PreparedChat, AppError> {
    let mut command = crate::installer::tool_program(installation)?;
    std::fs::create_dir_all(directory)
        .map_err(|_| AppError::new("run_directory", "无法创建会话运行目录。"))?;
    let profile = RunProfile::new(directory, "chat-")
        .map_err(|_| AppError::new("run_directory", "无法准备本次会话。"))?;
    let scratch = profile.path().join("workspace");
    std::fs::create_dir(&scratch)
        .map_err(|_| AppError::new("run_directory", "无法准备会话工作目录。"))?;
    let workdir = workdir.unwrap_or(&scratch);
    if !workdir.is_dir() {
        return Err(AppError::new(
            "project_missing",
            "项目文件夹已移除，请重新选择。",
        ));
    }
    isolation::apply_chat(&mut command, profile.path())?;
    command.args([
        "exec",
        "--json",
        "--ephemeral",
        "--ignore-user-config",
        "--skip-git-repo-check",
        "--color",
        "never",
    ]);
    let sandbox = permissions::sandbox_mode(&member.permission);
    command.args(["--sandbox", sandbox]);
    let model = &resolved_model.model_id;
    let mut overrides = vec![
        "approval_policy=\"never\"".into(),
        "sandbox_workspace_write.exclude_tmpdir_env_var=true".into(),
        "sandbox_workspace_write.exclude_slash_tmp=true".into(),
        format!("model={}", config_string(model)),
        "shell_environment_policy.inherit=\"core\"".into(),
        "shell_environment_policy.exclude=[\"HANALOOM_MODEL_KEY\",\"HANALOOM_TOOLS_TOKEN\"]".into(),
        "windows.sandbox=\"unelevated\"".into(),
        "features.shell_tool=true".into(),
    ];
    // Chat Completions 没有托管搜索协议，联网时仍可使用本轮提供的网页工具。
    if !network || matches!(&auth, CodexAuth::Api(r) if !r.meter_from_cli) {
        overrides.push("web_search=\"disabled\"".into());
    }
    if sandbox == "workspace-write" {
        // Codex 不继承系统临时目录的写权限。只允许本次运行自己的临时区，
        // 让测试库和探针能随 RunProfile 回收，不进入共享项目或 Git 变更。
        let temp = profile.path().join("tmp");
        command.arg("--add-dir").arg(&temp);
        let path = config_string(&temp.to_string_lossy());
        for name in ["TEMP", "TMP", "TMPDIR"] {
            overrides.push(format!("shell_environment_policy.set.{name}={path}"));
        }
        overrides.push(format!(
            "shell_environment_policy.set.PYTHONPYCACHEPREFIX={}",
            config_string(&temp.join("pycache").to_string_lossy())
        ));
        overrides.push(format!("sandbox_workspace_write.network_access={network}"));
    }
    let (endpoint, secret) = match auth {
        CodexAuth::Login(home) => {
            // CLI 自行读取登录材料。账号只绑定当前子进程，项目仍执行原权限规则。
            command.env("CODEX_HOME", home);
            overrides.push("model_provider=\"openai\"".into());
            (String::new(), Zeroizing::new(String::new()))
        }
        CodexAuth::Api(route) => {
            command
                .env("CODEX_HOME", profile.path())
                .env("HANALOOM_MODEL_KEY", route.token.as_str());
            // 隔离的临时目录没有用户插件，技能和 MCP 由 Hanaloom 按本轮绑定提供。
            // 跳过插件目录同步与分析上报，仍等 CLI 正常退出，保留结束事件后的失败。
            overrides.extend([
                "analytics.enabled=false".into(),
                "model_provider=\"hanaloom\"".into(),
                "model_providers.hanaloom.name=\"Hanaloom\"".into(),
                format!(
                    "model_providers.hanaloom.base_url={}",
                    config_string(&route.endpoint)
                ),
                "model_providers.hanaloom.wire_api=\"responses\"".into(),
                "model_providers.hanaloom.env_key=\"HANALOOM_MODEL_KEY\"".into(),
                "model_providers.hanaloom.requires_openai_auth=false".into(),
                "model_providers.hanaloom.request_max_retries=0".into(),
                "model_providers.hanaloom.stream_max_retries=0".into(),
            ]);
            (route.endpoint.clone(), route.token.clone())
        }
    };
    if !member.prompt.trim().is_empty() {
        overrides.push(format!(
            "developer_instructions={}",
            config_string(&member.prompt)
        ));
    }
    match member.reasoning {
        ReasoningEffort::OfficialDefault => {}
        ReasoningEffort::ToolDefault => {
            return Err(AppError::new(
                "reasoning_unavailable",
                "隔离会话不能沿用未核实的工具思考设置，请选择官方默认或具体档位。",
            ));
        }
        ReasoningEffort::None
        | ReasoningEffort::Minimal
        | ReasoningEffort::Low
        | ReasoningEffort::Medium
        | ReasoningEffort::High
        | ReasoningEffort::Xhigh
        | ReasoningEffort::Max => {
            // Codex 进程使用 xhigh，自定义服务通过本轮路由接收模型要求的 max。
            let cli_effort = if member.reasoning == ReasoningEffort::Max {
                &ReasoningEffort::Xhigh
            } else {
                &member.reasoning
            };
            let effort = serde_json::to_value(cli_effort)
                .map_err(|_| AppError::new("reasoning", "思考设置无效。"))?;
            overrides.push(format!(
                "model_reasoning_effort={}",
                config_string(effort.as_str().unwrap_or("medium"))
            ));
        }
        _ => {
            return Err(AppError::new(
                "reasoning_unsupported",
                "此 Codex 版本不接受所选思考档位，请选择官方默认或受支持档位。",
            ));
        }
    }
    for value in overrides {
        command.arg("-c").arg(value);
    }
    command.arg("-").current_dir(workdir);
    Ok(PreparedChat::new(
        installation,
        command,
        profile,
        secret,
        endpoint,
        events::Format::Codex,
        resolved_model,
    ))
}

impl PreparedChat {
    fn new(
        installation: &ToolInstallation,
        mut command: Command,
        profile: RunProfile,
        secret: Zeroizing<String>,
        endpoint: String,
        format: events::Format,
        resolved_model: hanaloom_core::UsageModel,
    ) -> Self {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Self {
            verify_on_start: Some(installation.clone()),
            workspace_sandbox: None,
            #[cfg(windows)]
            workspace: None,
            tools_token: Default::default(),
            command,
            _profile: profile,
            secret,
            endpoint,
            version: installation.version.clone(),
            format,
            read_only_option: None,
            prompt_prefix: String::new(),
            prompt_argument: None,
            route: None,
            meter: Default::default(),
            resolved_model,
        }
    }

    pub(crate) fn bind_team_notice(&self, check: impl Fn() -> bool + Send + Sync + 'static) {
        if let Some(route) = &self.route {
            route.progress.bind_team_notice(check);
        }
    }

    pub(crate) fn bind_user_updates(&self, updates: UserUpdates) {
        if let Some(route) = &self.route {
            route.progress.bind_user_updates(updates);
        }
    }

    pub(crate) fn bind_cancel(&self, cancel: std::sync::Arc<AtomicBool>) {
        if let Some(route) = &self.route {
            route.progress.bind_cancel(cancel);
        }
    }
    fn validate_launch(&mut self, cancel: &AtomicBool) -> Result<(), AppError> {
        if cancel.load(Ordering::Acquire) {
            return Err(AppError::new("cancelled", "本轮会话已停止。"));
        }
        let Some(installation) = self.verify_on_start.take() else {
            return Ok(());
        };
        if installation.runtime_id == "zCode" {
            crate::installer::verify_installation(&installation, cancel)?;
        }
        // 运行前重新核对版本、入口和实际启动程序。安装阶段另行执行版本探测。
        let current = crate::installer::tool_program(&installation)?;
        if current.get_program() != self.command.get_program() {
            return Err(AppError::new(
                "version_mismatch",
                "CLI 的启动程序已改变，请重新检测。",
            ));
        }
        Ok(())
    }

    pub fn bind_usage(
        &self,
        sink: impl Fn(&str, hanaloom_core::TokenReport) -> Result<(), AppError> + Send + Sync + 'static,
    ) {
        let meter = self
            .route
            .as_ref()
            .filter(|r| !r.meter_from_cli)
            .map_or(&self.meter, |route| &route.meter);
        meter.bind(Box::new(sink));
    }

    #[cfg(windows)]
    pub(crate) fn prepare_workspace(&mut self, cancel: &AtomicBool) -> Result<(), AppError> {
        if let Some(scope) = self.workspace_sandbox.take() {
            self.workspace = crate::workspace_host::Workspace::prepare(
                &mut self.command,
                self._profile.path(),
                &scope,
                cancel,
            )?
            .map(std::sync::Arc::new);
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(crate) fn workspace(&self) -> Option<std::sync::Arc<crate::workspace_host::Workspace>> {
        self.workspace.clone()
    }

    pub fn execute(
        self,
        prompt: &str,
        cancel: &AtomicBool,
        on_output: impl FnMut(ChatOutput) -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        self.execute_with_images(prompt, &[], cancel, false, on_output)
    }

    pub(crate) fn execute_with_images(
        mut self,
        prompt: &str,
        images: &[hanaloom_core::ChatImageData],
        cancel: &AtomicBool,
        show_preview: bool,
        mut on_output: impl FnMut(ChatOutput) -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        on_output(ChatOutput::Activity("正在准备本轮 Agent…"))?;
        self.validate_launch(cancel)?;
        if let Some((flag, value)) = self.read_only_option {
            self.command.args([flag, value]);
        }
        #[cfg(windows)]
        let workspace = {
            if self._profile.restricted() {
                self.prepare_workspace(cancel)?;
                self.command = crate::workspace_host::wrap(&self.command)?;
            }
            self.workspace()
        };
        let prompt = format!("{}\n{prompt}", self.prompt_prefix);
        let prompt = self.image_prompt(&prompt, images)?;
        let stdin_prompt = if let Some(argument) = self.prompt_argument {
            // Kimi 的 print 协议只接收参数；Windows 命令行有长度上限，不能静默截断历史。
            if prompt.encode_utf16().count() > 24000 {
                return Err(AppError::new(
                    "prompt_limit",
                    "此 CLI 的单次输入超过 Windows 参数容量，请新建会话或缩短输入。",
                ));
            }
            self.command.arg(argument).arg(prompt.as_ref());
            ""
        } else {
            &prompt
        };
        let result = run_with_format(
            &mut self.command,
            stdin_prompt,
            cancel,
            Duration::from_secs(900),
            [
                &self.secret,
                &self.endpoint,
                self.route.as_ref().map_or("", |route| route.token.as_str()),
                self.route
                    .as_ref()
                    .map_or("", |route| route.endpoint.as_str()),
                self.tools_token.as_str(),
            ],
            self.format,
            self.route
                .as_ref()
                .is_none_or(|r| r.meter_from_cli)
                .then_some((&self.meter, self.resolved_model.model_id.as_str())),
            self.route.as_ref().map(|route| &route.progress),
            show_preview,
            |event| {
                #[cfg(windows)]
                let event = if let Some(view) = &workspace {
                    // 副本中的调用回执尚不能证明原项目已经改变。只登记最终实际写回的文件。
                    if matches!(event, ChatOutput::EditedPath(_)) {
                        return Ok(());
                    }
                    view.map_event(event)
                } else {
                    event
                };
                on_output(event)
            },
        );
        #[cfg(windows)]
        if let Some(view) = workspace {
            let publish = if !cancel.load(Ordering::Acquire) {
                view.sync(true, cancel)
            } else {
                Ok(())
            };
            for path in view.published()? {
                on_output(ChatOutput::EditedPath(path))?;
            }
            publish?;
        }
        if result.is_ok() && self.route.as_ref().is_some_and(|r| r.images.missing()) {
            return Err(AppError::new(
                "image_unconfirmed",
                "此次请求未取得图片传输回执，请重新发送。",
            ));
        }
        if result.is_err()
            && !cancel.load(Ordering::Relaxed)
            && self
                .route
                .as_ref()
                .is_some_and(|r| r.exhausted.load(Ordering::Relaxed))
        {
            return Err(AppError::new(
                "account_empty",
                "当前账号额度已用尽，请检查账号或选择备用账号。",
            ));
        }
        // CLI 可能把已确认的路由失败折叠为通用退出错误，优先保留本次请求的实际原因。
        if let Err(error) = &result
            && matches!(
                error.code.as_str(),
                "agent_exit" | "agent_failed" | "run_timeout"
            )
            && !cancel.load(Ordering::Relaxed)
            && let Some(reason) = self.route.as_ref().and_then(|r| r.progress.take_failure())
        {
            return Err(reason);
        }
        if matches!(self.format, events::Format::Kimi) {
            let saved = kimi_usage::collect(self._profile.path(), &self.meter);
            return result.and(saved);
        }
        result
    }
}

pub fn supports(runtime: &str) -> bool {
    hanaloom_core::agent_adapter(runtime).is_some()
}

enum ReadEvent {
    Line(Vec<u8>),
    End,
    ReadFailed(std::io::ErrorKind),
}

/// JSONL 读取和 stdin 写入均不阻塞停止轮询；限制缓冲，子进程退出时关闭整个 Job。
pub fn run_process(
    command: &mut Command,
    prompt: &str,
    cancel: &AtomicBool,
    timeout: Duration,
    secret: &str,
    endpoint: &str,
    on_output: impl FnMut(ChatOutput) -> Result<(), AppError>,
) -> Result<(), AppError> {
    run_with_format(
        command,
        prompt,
        cancel,
        timeout,
        [secret, endpoint, "", "", ""],
        events::Format::Native,
        None,
        None,
        false,
        on_output,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_with_format(
    command: &mut Command,
    prompt: &str,
    cancel: &AtomicBool,
    timeout: Duration,
    sensitive: [&str; 5],
    format: events::Format,
    meter: Option<(&meter::Meter, &str)>,
    progress: Option<&router::Progress>,
    show_preview: bool,
    mut on_output: impl FnMut(ChatOutput) -> Result<(), AppError>,
) -> Result<(), AppError> {
    let [secret, endpoint, ..] = sensitive;
    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::new("cancelled", "已停止。"));
    }
    let mut child = command
        .spawn()
        .map_err(|_| AppError::new("spawn_failed", "无法启动 Agent，请检查安装或重新安装。"))?;
    let mut guard = match crate::process_guard::ProcessGuard::attach(&child) {
        Ok(guard) => Some(guard),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let input = child.stdin.take();
    let output = child.stdout.take();
    let errors = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || {
        let mut tail = Vec::new();
        if let Some(mut errors) = errors {
            let mut chunk = [0_u8; 2048];
            while let Ok(count) = errors.read(&mut chunk) {
                if count == 0 {
                    break;
                }
                tail.extend_from_slice(&chunk[..count]);
                if tail.len() > 16384 {
                    tail.drain(..tail.len() - 16384);
                }
            }
        }
        String::from_utf8_lossy(&tail).into_owned()
    });
    // 单条工具回执可能包含整个文件。只预读一条，消费慢时让管道施加背压。
    let (sender, receiver) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        if let Some(output) = output {
            read_events::read(BufReader::new(output), format, |event| {
                sender.send(event).is_ok()
            });
        } else {
            let _ = sender.send(ReadEvent::ReadFailed(std::io::ErrorKind::BrokenPipe));
        }
    });
    let prompt = Zeroizing::new(prompt.to_owned());
    let writer = std::thread::spawn(move || {
        input.is_some_and(|mut stdin| stdin.write_all(prompt.as_bytes()).is_ok())
    });
    // 长任务可能持续多轮。只有实际工具、回复或模型用量进展才续期，状态心跳不续期。
    let mut last_progress = Instant::now();
    let mut complete = false;
    let mut replied = false;
    let mut closed = false;
    let mut seen = std::collections::HashSet::new();
    let mut event_kinds = std::collections::BTreeSet::new();
    let mut decoder = events::Decoder::new(format);
    let mut tools = tool_progress::ToolProgress::default();
    let route_preview = show_preview && matches!(format, events::Format::Codex);
    let show_preview = show_preview && matches!(format, events::Format::Gemini);
    let mut next_preview = last_progress;
    let mut preview_pending = false;
    let result = (|| {
        on_output(ChatOutput::Activity("Agent 已启动，等待模型响应…"))?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(AppError::new("cancelled", "已停止。"));
            }
            if last_progress.elapsed() >= timeout {
                return Err(AppError::new(
                    "run_timeout",
                    "Agent 长时间没有返回工具结果或模型输出，本机已停止等待。请查看最后一步后重试。",
                ));
            }
            if let Some(label) = progress.and_then(router::Progress::take_reconnect) {
                last_progress = Instant::now();
                if route_preview {
                    on_output(ChatOutput::Preview(String::new()))?;
                }
                on_output(ChatOutput::Step(hanaloom_core::ToolActivity {
                    call: uuid::Uuid::new_v4().to_string(),
                    phase: hanaloom_core::StepPhase::Note,
                    label,
                    input: String::new(),
                    output: String::new(),
                }))?;
            }
            if let Some(message) = progress.and_then(router::Progress::take) {
                on_output(ChatOutput::Activity(message))?;
            }
            if route_preview && let Some(text) = progress.and_then(router::Progress::take_preview) {
                last_progress = Instant::now();
                let text = diagnostics::redact_reply(&text, &sensitive, true);
                if !text.trim().is_empty() {
                    on_output(ChatOutput::Preview(text))?;
                }
            }
            if preview_pending && Instant::now() >= next_preview {
                let text = diagnostics::redact_reply(decoder.reply_preview(), &sensitive, true);
                preview_pending = false;
                if !text.trim().is_empty() {
                    on_output(ChatOutput::Preview(text))?;
                    next_preview = Instant::now() + Duration::from_millis(100);
                }
            }
            if !closed {
                let poll = Duration::from_millis(60);
                let wait = if preview_pending {
                    poll.min(next_preview.saturating_duration_since(Instant::now()))
                } else {
                    poll
                };
                match receiver.recv_timeout(wait) {
                    Ok(ReadEvent::Line(line)) => {
                        if line.iter().all(u8::is_ascii_whitespace) {
                            continue;
                        }
                        let original: Value = serde_json::from_slice(&line).map_err(|_| {
                            AppError::new(
                                "cli_protocol",
                                "Agent 返回了无法识别的事件，请检查 CLI 版本。",
                            )
                        })?;
                        if event_kinds.len() < 20 {
                            event_kinds.insert(
                                original["type"]
                                    .as_str()
                                    .unwrap_or("unknown")
                                    .chars()
                                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
                                    .take(50)
                                    .collect::<String>(),
                            );
                        }
                        if let Some((meter, model)) = meter
                            && let Some((id, counts)) = meter::cli(format, model, &original)
                        {
                            meter.report(&id, counts)?;
                            last_progress = Instant::now();
                        }
                        if matches!(format, events::Format::Claude)
                            && let Some(message) = claude::environment(&original)
                        {
                            on_output(ChatOutput::Activity(message))?;
                        }
                        let steps = tools.events(format, &original);
                        let has_tools = !steps.is_empty();
                        if has_tools {
                            last_progress = Instant::now();
                        }
                        for step in tool_progress::details(format, &original, steps, &sensitive) {
                            on_output(ChatOutput::Step(step))?;
                        }
                        for path in decoder.confirmed_edits(&original) {
                            on_output(ChatOutput::EditedPath(path))?;
                        }
                        let gemini_text = show_preview
                            && original["type"] == "message"
                            && original["role"] == "assistant";
                        let converted = decoder.convert(original).map_err(|error| {
                            AppError::new(
                                &error.code,
                                &diagnostics::redact(&error.message, secret, endpoint),
                            )
                        })?;
                        preview_pending |= gemini_text;
                        let Some(event) = converted else {
                            continue;
                        };
                        if gemini_text
                            || matches!(
                                event["type"].as_str(),
                                Some(
                                    "tool_call"
                                        | "tool_result"
                                        | "item.completed"
                                        | "final"
                                        | "turn.completed"
                                )
                            )
                        {
                            last_progress = Instant::now();
                        }
                        match event.get("type").and_then(Value::as_str) {
                            Some("tool_call") if !has_tools => {
                                on_output(ChatOutput::Tool("Agent 调用了工具".into()))?
                            }
                            Some("tool_result") if !has_tools => {
                                on_output(ChatOutput::Tool("工具已返回结果".into()))?
                            }
                            Some("session") | Some("status") => {
                                on_output(ChatOutput::Activity("Agent 正在处理任务…"))?;
                            }
                            Some("final") => {
                                preview_pending = false;
                                if event.pointer("/reason/kind").and_then(Value::as_str)
                                    != Some("completed")
                                {
                                    return Err(AppError::new(
                                        "agent_failed",
                                        "Agent 未完成任务，请检查模型和权限设置。",
                                    ));
                                }
                                complete = true;
                                let text =
                                    event.get("text").and_then(Value::as_str).ok_or_else(|| {
                                        AppError::new("cli_protocol", "Agent 最终回复格式无效。")
                                    })?;
                                let safe = diagnostics::redact_reply(text, &sensitive, false);
                                if !safe.trim().is_empty() && !replied {
                                    on_output(ChatOutput::Reply(safe))?;
                                    replied = true;
                                }
                            }
                            Some("turn.completed") => complete = true,
                            Some("turn.failed") | Some("error") => {
                                if crate::accounts::quota_error(&event) {
                                    return Err(AppError::new(
                                        "account_empty",
                                        "当前账号额度已用尽。",
                                    ));
                                }
                                let detail = event
                                    .get("error")
                                    .or_else(|| event.get("message"))
                                    .map(|value| {
                                        value
                                            .as_str()
                                            .or_else(|| value["message"].as_str())
                                            .map(str::to_owned)
                                            .unwrap_or_else(|| value.to_string())
                                    })
                                    .unwrap_or_default();
                                return Err(AppError::new(
                                    "agent_failed",
                                    &format!(
                                        "Agent 调用失败。{}",
                                        diagnostics::redact(&detail, secret, endpoint)
                                    ),
                                ));
                            }
                            Some("thread.started") | Some("turn.started") => {
                                on_output(ChatOutput::Activity("正在思考…"))?
                            }
                            Some("item.started") if !has_tools => {
                                on_output(ChatOutput::Activity("正在处理任务…"))?
                            }
                            Some("item.completed") => {
                                if let Some(item) = event.get("item") {
                                    if item.get("type").and_then(Value::as_str)
                                        == Some("agent_message")
                                    {
                                        let id = item
                                            .get("id")
                                            .and_then(Value::as_str)
                                            .ok_or_else(|| {
                                                AppError::new("cli_protocol", "回复缺少事件标识。")
                                            })?;
                                        if seen.insert(id.to_owned()) {
                                            let text = item
                                                .get("text")
                                                .and_then(Value::as_str)
                                                .ok_or_else(|| {
                                                    AppError::new("cli_protocol", "回复内容无效。")
                                                })?;
                                            let safe =
                                                diagnostics::redact_reply(text, &sensitive, false);
                                            if !safe.trim().is_empty() {
                                                on_output(ChatOutput::Reply(safe))?;
                                                replied = true;
                                            }
                                        }
                                    } else if matches!(format, events::Format::Codex)
                                        && item["type"] == "reasoning"
                                    {
                                        // Codex exec 的 reasoning 条目明确是公开摘要。其他协议的同名字段不能照此处理。
                                        if let (Some(id), Some(summary)) =
                                            (item["id"].as_str(), item["text"].as_str())
                                            && seen.insert(id.to_owned())
                                            && !summary.trim().is_empty()
                                        {
                                            on_output(ChatOutput::PublicSummary(
                                                diagnostics::redact(summary, secret, endpoint),
                                            ))?;
                                        }
                                    } else if item["type"] == "todo_list" {
                                        let list = item["items"]
                                            .as_array()
                                            .into_iter()
                                            .flatten()
                                            .filter_map(|row| {
                                                Some(format!(
                                                    "{} {}",
                                                    if row["completed"] == true {
                                                        "✓"
                                                    } else {
                                                        "○"
                                                    },
                                                    row["text"].as_str()?
                                                ))
                                            })
                                            .collect::<Vec<_>>()
                                            .join("\n");
                                        on_output(ChatOutput::Step(hanaloom_core::ToolActivity {
                                            call: String::new(),
                                            phase: hanaloom_core::StepPhase::Note,
                                            label: "任务清单已更新".into(),
                                            input: String::new(),
                                            output: diagnostics::activity_text(&list, &sensitive),
                                        }))?;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    Ok(ReadEvent::End) | Err(mpsc::RecvTimeoutError::Disconnected) => closed = true,
                    Ok(ReadEvent::ReadFailed(std::io::ErrorKind::OutOfMemory)) => {
                        return Err(AppError::new(
                            "cli_memory",
                            "读取 Agent 事件时可用内存不足。",
                        ));
                    }
                    Ok(ReadEvent::ReadFailed(_)) => {
                        return Err(AppError::new("cli_protocol", "读取 Agent 事件流失败。"));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            } else {
                std::thread::sleep(Duration::from_millis(60));
            }
            if let Some(status) = child
                .try_wait()
                .map_err(|_| AppError::new("process_wait", "无法读取 Agent 退出状态。"))?
            {
                // CLI 已退出时先关闭其进程树。遗留子进程可能仍持有输出管道。
                drop(guard.take());
                if !closed {
                    continue;
                }
                complete |= decoder.completed_on_exit();
                return if status.success() && complete && replied {
                    Ok(())
                } else {
                    Err(AppError::new(
                        "agent_exit",
                        &format!(
                            "Agent 未正常完成回复（退出码 {:?}，完成事件 {}，回复 {}；事件：{}）。",
                            status.code(),
                            complete,
                            replied,
                            event_kinds.into_iter().collect::<Vec<_>>().join(", ")
                        ),
                    ))
                };
            }
        }
    })();
    // 先终止进程树、解除有界通道等待，再回收读取线程，避免停止时死锁。
    drop(guard);
    let _ = child.kill();
    let _ = child.wait();
    drop(receiver);
    let _ = reader.join();
    let wrote = writer.join().unwrap_or(false);
    let diagnostic = stderr_reader.join().unwrap_or_default();
    if let Err(error) = &result
        && matches!(error.code.as_str(), "agent_exit" | "agent_failed")
        && !diagnostic.trim().is_empty()
    {
        // stderr 汇集了整个运行中所有命令的输出。明确的结构化错误只补充相关连接诊断。
        let diagnostic = if error.code == "agent_failed" {
            let Some(line) = diagnostic.lines().rev().find(|line| {
                let line = line.to_ascii_lowercase();
                [
                    "connection refused",
                    "econnrefused",
                    "connection reset",
                    "connect timeout",
                    "certificate verify failed",
                    "dns error",
                    "failed to connect",
                ]
                .iter()
                .any(|pattern| line.contains(pattern))
            }) else {
                return result;
            };
            line
        } else {
            &diagnostic
        };
        let mut diagnostic = diagnostics::redact_reply(diagnostic, &sensitive, false);
        if error.code == "agent_exit" {
            diagnostic = diagnostics::exit_detail(&diagnostic);
        }
        let detail = diagnostics::redact(&diagnostic, secret, endpoint);
        return Err(AppError::new(
            &error.code,
            &if error.code == "agent_exit" {
                format!("Agent 未完成：{detail}")
            } else {
                format!("{}\n诊断：{detail}", error.message)
            },
        ));
    }
    if !wrote && result.is_ok() {
        return Err(AppError::new("stdin_failed", "发送内容未完整写入 Agent。"));
    }
    result
}

#[cfg(test)]
mod code_tool_tests {
    use super::*;
    use hanaloom_core::{PermissionMode, RunModelPreset, UsageModel};

    #[test]
    fn native_editor_respects_the_effective_sandbox_and_protocol() {
        use PermissionMode::{Full, ReadOnly, Workspace};
        for permission in [ReadOnly, Workspace, Full] {
            assert!(!use_code_catalog(
                &ApiProtocol::OpenAiResponses,
                &permission
            ));
            assert_eq!(
                use_code_catalog(&ApiProtocol::OpenAiChat, &permission),
                cfg!(windows) && permission != ReadOnly
            );
        }
    }

    #[test]
    fn code_catalog_contains_only_the_selected_model_and_declared_capabilities() {
        let mut model = UsageModel {
            model_id: "private-coding-model".into(),
            provider_id: "local-provider-id".into(),
            provider_name: "local-provider-name".into(),
            cli_context_window: None,
            preset: None,
        };
        let catalog = code_catalog(&model);
        assert_eq!(catalog["models"].as_array().unwrap().len(), 1);
        let entry = &catalog["models"][0];
        assert_eq!(entry["slug"], model.model_id);
        assert_eq!(entry["shell_type"], "unified_exec");
        assert_eq!(entry["apply_patch_tool_type"], "freeform");
        assert!(entry.get("input_modalities").is_none());
        assert!(entry.get("context_window").is_none());
        assert_eq!(entry["truncation_policy"]["limit"], u32::MAX);
        assert!(!catalog.to_string().contains("local-provider"));
        let mut preset = RunModelPreset::native(
            &Snapshot::default(),
            &model.model_id,
            &ApiProtocol::OpenAiChat,
            None,
        );
        for images in [false, true] {
            preset.context_window = Some(65536);
            preset.image_input = Some(images);
            model.preset = Some(preset.clone());
            let entry = &code_catalog(&model)["models"][0];
            assert_eq!(entry["context_window"], 65536);
            assert_eq!(entry["truncation_policy"]["limit"], 65536);
            assert_eq!(
                entry["input_modalities"],
                if images {
                    serde_json::json!(["text", "image"])
                } else {
                    serde_json::json!(["text"])
                }
            );
        }
    }
}
