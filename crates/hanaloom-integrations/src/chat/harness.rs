use super::PreparedChat;
use base64::{Engine, engine::general_purpose::STANDARD};
use hanaloom_core::{
    ApiProtocol, AppError, AuthKind, Member, Provider, ReasoningEffort, ToolInstallation,
};
use serde_json::json;
use std::path::Path;

#[cfg(windows)]
mod workspace_acl;

/// 图片和工具共用一次 headless 启动。重复覆盖 inject 会让先注册的扩展失效。
fn inject(patch: &mut Vec<serde_json::Value>, service: &str) -> Result<(), AppError> {
    if let Some(runner) = patch
        .iter_mut()
        .find(|item| item["id"] == "headless-runner")
    {
        let deps = runner["inject"]
            .as_array_mut()
            .ok_or_else(|| AppError::new("config", "Harness 的插件配置无效。"))?;
        if !deps.iter().any(|dep| dep == service) {
            deps.push(json!(service));
        }
    } else {
        patch.push(json!({"id":"headless-runner","inject":["headlessStartup",service]}));
    }
    Ok(())
}

pub(super) fn mount_tools(profile: &Path, endpoint: &str) -> Result<(), AppError> {
    let failed = || AppError::new("tool_config", "无法挂载本轮 Harness 工具。");
    let entry = profile.join("hanaloom-tools.mjs");
    std::fs::write(&entry, include_bytes!("harness_tools.mjs")).map_err(|_| failed())?;
    let url = reqwest::Url::from_file_path(entry).map_err(|_| failed())?;
    let path = profile.join("run.patch.yml");
    let mut patch: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(&path).map_err(|_| failed())?)
            .map_err(|_| failed())?;
    patch.push(
        json!({"insert":[{"id":"hanaloom-tools","name":url.as_str(),"config":{"url":endpoint}}]}),
    );
    inject(&mut patch, "hanaloomTools")?;
    std::fs::write(path, serde_json::to_vec(&patch).map_err(|_| failed())?).map_err(|_| failed())
}

/// headless 从 stdin 收取文本。本轮专用扩展在进入模型前调用 Harness 自己的附件接收接口。
pub(super) fn image_prompt(
    profile: &Path,
    prompt: &str,
    images: &[hanaloom_core::ChatImageData],
) -> Result<String, AppError> {
    let failed = || AppError::new("image_config", "无法准备 Harness 本轮的图片输入。");
    let marker = format!("hanaloom-image-{}", uuid::Uuid::new_v4());
    let mut parts: Vec<_> = images
        .iter()
        .map(|img| {
            json!({
                "type":"image","mediaType":img.mime,"data":STANDARD.encode(&img.bytes)
            })
        })
        .collect();
    parts.push(json!({"type":"text","text":prompt}));
    let entry = profile.join("prompt-images.mjs");
    std::fs::write(&entry, include_bytes!("harness_images.mjs")).map_err(|_| failed())?;
    std::fs::write(
        profile.join("prompt-parts.json"),
        serde_json::to_vec(&parts).map_err(|_| failed())?,
    )
    .map_err(|_| failed())?;
    let url = reqwest::Url::from_file_path(entry).map_err(|_| failed())?;
    let path = profile.join("run.patch.yml");
    let mut patch: Vec<serde_json::Value> =
        serde_json::from_slice(&std::fs::read(&path).map_err(|_| failed())?)
            .map_err(|_| failed())?;
    let model = patch
        .iter_mut()
        .find(|p| p["id"] == "llm-pi-ai")
        .and_then(|p| p.pointer_mut("/config/providers/hanaloom/models/0"))
        .ok_or_else(failed)?;
    // 未声明能力时允许本次明确的图片请求交由服务判断，持久模型设置不变。
    model["input"] = json!(["text", "image"]);
    patch.push(json!({"insert":[{"id":"hanaloom-prompt-images","name":url.as_str(),"config":{"marker":marker}}]}));
    inject(&mut patch, "hanaloomPromptImages")?;
    std::fs::write(path, serde_json::to_vec(&patch).map_err(|_| failed())?)
        .map_err(|_| failed())?;
    Ok(marker)
}

pub(super) fn build(
    installation: &ToolInstallation,
    member: &Member,
    project: Option<&Path>,
    directory: &Path,
    provider: &Provider,
    mut resolved_model: hanaloom_core::UsageModel,
    network: bool,
) -> Result<PreparedChat, AppError> {
    let model = resolved_model.model_id.as_str();
    let mut command = crate::installer::tool_program(installation)?;
    if provider.protocol == ApiProtocol::Anthropic && provider.auth_kind == AuthKind::Bearer {
        return Err(AppError::new(
            "protocol_unsupported",
            "此 Harness 入口的 Anthropic 连接需要 API Key 认证。",
        ));
    }
    // CLI 强制要求配置认证值。只给它本次回环路由的令牌，真正的上游认证由路由按服务配置处理。
    let route = super::router::Route::start(
        provider,
        model,
        provider.protocol.clone(),
        member.reasoning == ReasoningEffort::Max,
    )?;
    let secret = route.token.clone();
    let endpoint = route.endpoint.clone();
    std::fs::create_dir_all(directory)
        .map_err(|_| AppError::new("run_directory", "无法创建运行目录。"))?;
    let profile = super::RunProfile::new(directory, "harness-")
        .map_err(|_| AppError::new("run_directory", "无法创建隔离配置。"))?;
    let scratch = profile.path().join("workspace");
    std::fs::create_dir(&scratch)
        .map_err(|_| AppError::new("run_directory", "无法创建会话目录。"))?;
    let workdir = project.unwrap_or(&scratch);
    if !workdir.is_dir() {
        return Err(AppError::new("project_missing", "项目文件夹已移除。"));
    }
    let mode = super::permissions::sandbox_mode(&member.permission);
    let api = match provider.protocol {
        ApiProtocol::OpenAiResponses => "openai-responses",
        ApiProtocol::OpenAiChat => "openai-completions",
        ApiProtocol::Anthropic => "anthropic-messages",
        ApiProtocol::Gemini => "google-generative-ai",
    };
    let mut definition = if let hanaloom_core::CredentialRef::Native { id } = &provider.credential {
        crate::native::scan()
            .profiles
            .into_iter()
            .find(|p| &p.public.id == id)
            .and_then(|mut p| p.model_metadata.remove(model))
            .unwrap_or_else(|| json!({"id":model}))
    } else {
        json!({"id":model})
    };
    if let Some(preset) = &resolved_model.preset {
        if let Some(context) = preset.context_window {
            definition["contextWindow"] = json!(context);
            resolved_model.cli_context_window = Some(context);
        }
        if let Some(images) = preset.image_input {
            definition["input"] = if images {
                json!(["text", "image"])
            } else {
                json!(["text"])
            };
        }
    }
    let mut selection = json!({"provider":"hanaloom", "model": model});
    match member.reasoning {
        ReasoningEffort::OfficialDefault => {}
        ReasoningEffort::Low => selection["reasoningEffort"] = json!("low"),
        ReasoningEffort::High => selection["reasoningEffort"] = json!("high"),
        ReasoningEffort::Xhigh | ReasoningEffort::Max => {
            selection["reasoningEffort"] = json!("max")
        }
        _ => {
            return Err(AppError::new(
                "reasoning_unsupported",
                "请选择默认、低、高或极高。",
            ));
        }
    }
    if let Some(effort) = selection
        .get("reasoningEffort")
        .and_then(serde_json::Value::as_str)
    {
        // 用户明确选择档位时才声明本次传参；默认不伪造能力或覆盖工具设置。
        if definition.get("reasoningEfforts").is_none() {
            let wire = if member.reasoning == ReasoningEffort::Xhigh {
                "xhigh"
            } else {
                effort
            };
            definition["reasoningEfforts"] = json!({effort: wire});
        }
    }
    // 仅写入此次运行的非机密参数。JSON 是 YAML 子集，避免字符串拼接破坏提示词与路径。
    let mut patch = json!([
        {"id":"llm-pi-ai", "config":{"providers":{"hanaloom":{"api":api,"baseURL":endpoint,"apiKeyEnv":"HANALOOM_MODEL_KEY","models":[definition]}}}},
        {"id":"agent-default-model", "config":selection},
        {"id":"system-prompt", "config":{"personaPrefix":member.prompt}},
        {"id":"sandbox-policy", "config":{"mode":mode,"workspaceRoot":workdir.to_string_lossy(),"additionalWritableRoots":[]}}
    ]);
    if !network {
        patch
            .as_array_mut()
            .expect("本轮配置为数组")
            .push(json!({"id":"tool-web","disabled":true}));
    }
    let path = profile.path().join("run.patch.yml");
    std::fs::write(
        &path,
        serde_json::to_vec(&patch).map_err(|_| AppError::new("config", "会话配置无效。"))?,
    )
    .map_err(|_| AppError::new("config", "无法保存临时会话配置。"))?;
    super::isolation::apply_chat(&mut command, profile.path())?;
    #[cfg(windows)]
    if mode == "workspace-write" {
        workspace_acl::prepare(workdir, &profile.path().join("tmp"))?;
    }
    command
        .args(["--profile", "headless", "--patch"])
        .arg(path)
        .arg("--json");
    // 完全权限在本次 patch 中已明确指定。此模式的 headless profile 不挂载权限预设服务。
    if member.permission != hanaloom_core::PermissionMode::Full {
        command.args(["--permission-mode", mode]);
    }
    command
        .args(["--approval-policy", "never", "-"])
        .current_dir(workdir)
        .env("DSH_HOME", profile.path())
        .env("HANALOOM_MODEL_KEY", secret.as_str());
    Ok(PreparedChat {
        route: Some(route),
        ..PreparedChat::new(
            installation,
            command,
            profile,
            secret,
            endpoint,
            super::events::Format::Native,
            resolved_model,
        )
    })
}
