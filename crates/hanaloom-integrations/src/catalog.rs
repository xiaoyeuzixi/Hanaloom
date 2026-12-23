use hanaloom_core::{AppError, RuntimeEntry, ToolInstallation};

const REGISTRY: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

// 命令只用于文件存在性探测；发现阶段不启动 CLI 或执行注册表安装指令。
const TOOLS: &[(&str, &str, &str, &str)] = &[
    ("codex", "Codex", "codex", "https://github.com/openai/codex"),
    (
        "claudeCode",
        "Claude Code",
        "claude",
        "https://code.claude.com/docs",
    ),
    (
        "codeBuddy",
        "CodeBuddy / WorkBuddy",
        "codebuddy",
        "https://www.codebuddy.ai/",
    ),
    (
        "zCode",
        "ZCode",
        "zcode",
        "https://github.com/zai-org/ZCode",
    ),
    (
        "deepSeekHarness",
        "DeepSeek Harness",
        "dsh",
        "https://github.com/deepseek-ai/deepseek-harness",
    ),
    (
        "antigravity",
        "Antigravity",
        "agy_acp_server",
        "https://antigravity.google/",
    ),
    ("openCode", "OpenCode", "opencode", "https://opencode.ai/"),
    (
        "geminiCli",
        "Gemini CLI",
        "gemini",
        "https://github.com/google-gemini/gemini-cli",
    ),
    (
        "qwenCode",
        "Qwen Code",
        "qwen",
        "https://github.com/QwenLM/qwen-code",
    ),
    (
        "kimiCode",
        "Kimi Code",
        "kimi",
        "https://github.com/MoonshotAI/kimi-code",
    ),
    (
        "copilotCli",
        "GitHub Copilot CLI",
        "copilot",
        "https://github.com/github/copilot-cli",
    ),
    (
        "cursorCli",
        "Cursor CLI",
        "cursor-agent",
        "https://cursor.com/docs/cli",
    ),
    (
        "kiroCli",
        "Kiro CLI",
        "kiro-cli",
        "https://kiro.dev/docs/cli/",
    ),
    ("qoderCli", "Qoder CLI", "qodercli", "https://qoder.com/"),
    ("pi", "Pi", "pi", "https://github.com/badlogic/pi-mono"),
    (
        "mistralVibe",
        "Mistral Vibe",
        "vibe",
        "https://github.com/mistralai/mistral-vibe",
    ),
    (
        "junie",
        "Junie",
        "junie",
        "https://www.jetbrains.com/junie/",
    ),
    ("goose", "Goose", "goose", "https://github.com/block/goose"),
    ("cline", "Cline", "cline", "https://github.com/cline/cline"),
    ("aider", "Aider", "aider", "https://aider.chat/"),
    ("amp", "Amp", "amp", "https://ampcode.com/"),
    (
        "auggie",
        "Augment Auggie",
        "auggie",
        "https://github.com/augmentcode/auggie",
    ),
];

pub(crate) fn known_runtime(id: &str) -> Option<&'static str> {
    TOOLS.iter().find(|tool| tool.0 == id).map(|tool| tool.0)
}

pub fn local_catalog() -> Vec<RuntimeEntry> {
    scan_local_tools().0
}

pub fn scan_local_tools() -> (Vec<RuntimeEntry>, Vec<ToolInstallation>) {
    let roots = crate::installer::system_search_paths();
    scan_at(&roots, crate::installer::node_availability())
}

fn scan_at(
    roots: &[std::path::PathBuf],
    node_available: impl Fn(&ToolInstallation) -> bool,
) -> (Vec<RuntimeEntry>, Vec<ToolInstallation>) {
    let mut rows = Vec::new();
    let mut installations = Vec::new();
    for &(id, name, command, url) in TOOLS.iter().filter(|(id, ..)| crate::chat::supports(id)) {
        let mut detected_version = None;
        let mut needs_node = false;
        let mut detected = id == "zCode" && crate::installer::zcode::system_bundle().is_some();
        let names = ["", ".exe", ".cmd", ".bat", ".ps1"].map(|ext| format!("{command}{ext}"));
        for root in roots {
            if let Some((version, candidate)) = crate::installer::inspect_local(root, id) {
                detected = true;
                if let Some(installation) = candidate {
                    detected_version = Some(version);
                    needs_node = installation.node_based && !node_available(&installation);
                    if needs_node {
                        continue;
                    }
                    installations.push(installation);
                    break;
                }
                if detected_version.is_none() {
                    detected_version = Some(version);
                }
            }
            detected |= names.iter().any(|name| root.join(name).is_file());
        }
        rows.push(RuntimeEntry {
            reasoning_efforts: hanaloom_core::adapter_efforts(id).to_vec(),
            id: id.into(),
            chat_images: hanaloom_core::supports_chat_images(id),
            project_permissions: hanaloom_core::project_permissions(id).to_vec(),
            name: name.into(),
            installed: detected,
            runnable: false,
            needs_node,
            using_system: detected,
            installed_version: detected_version,
            latest_version: None,
            installable: crate::installer::supported(id),
            managed: false,
            source_url: url.into(),
            transport: "隔离 CLI".into(),
            note: if id == "zCode" {
                "安装时从本机 ZCode 提取独立 CLI。缺少 ZCode 时由 WinGet 安装官方 Windows 桌面包。"
            } else if id == "kimiCode" {
                "上下文优先采用配置值；未知时 Kimi 临时使用 32768 token 运行预算。"
            } else if command.is_empty() {
                "待确认正式 CLI 与维护来源，暂不猜测安装命令。"
            } else {
                "自定义模型使用独立运行配置；安装与模型调用分别验证。"
            }
            .into(),
        });
    }
    (rows, installations)
}

pub async fn registry_catalog() -> Result<Vec<RuntimeEntry>, AppError> {
    let response = crate::http::client()?
        .get(REGISTRY)
        .send()
        .await
        .map_err(|_| {
            AppError::new(
                "registry_network",
                "无法获取 ACP 工具目录，请检查网络后重试。",
            )
        })?;
    let json = crate::http::read_json(response).await?;
    let agents = json
        .get("agents")
        .and_then(|v| v.as_array())
        .ok_or_else(|| AppError::new("registry_format", "ACP 目录格式发生变化，请更新应用。"))?;
    Ok(agents
        .iter()
        .take(1000)
        .filter_map(|agent| {
            let id = agent.get("id")?.as_str()?;
            let name = agent.get("name")?.as_str()?;
            if id.len() > 160 || name.len() > 200 {
                return None;
            }
            let source = agent
                .get("repository")
                .or_else(|| agent.get("website"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let source = crate::http::normalize_url(source).unwrap_or_default();
            let windows = agent
                .pointer("/distribution/binary/windows-x86_64")
                .is_some()
                || agent.pointer("/distribution/npx").is_some()
                || agent.pointer("/distribution/uvx").is_some();
            Some(RuntimeEntry {
                reasoning_efforts: Vec::new(),
                id: format!("acp:{id}"),
                chat_images: false,
                project_permissions: Vec::new(),
                name: name.into(),
                installed: false,
                runnable: false,
                needs_node: false,
                using_system: false,
                installed_version: None,
                latest_version: None,
                installable: false,
                managed: false,
                source_url: source,
                transport: "ACP 目录".into(),
                note: if windows {
                    "目录包含 Windows 或包管理分发；可能为第三方适配器，尚未安装或验证。"
                } else {
                    "目录尚未提供已识别的 Windows 分发方式。"
                }
                .into(),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn local_package_survives_a_stale_shim_missing_node_and_rescan() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("旧版本");
        let second = temp.path().join("应用 目录");
        let roots = [first.clone(), second.clone()];
        fs::create_dir(&first).unwrap();
        fs::write(first.join("dsh.cmd"), "exit 1").unwrap();
        let (rows, tools) = scan_at(&roots, |_| true);
        let dsh = rows.iter().find(|r| r.id == "deepSeekHarness").unwrap();
        assert!(dsh.installed && dsh.installed_version.is_none() && !dsh.needs_node);
        assert!(tools.is_empty());
        let package = second.join("node_modules/@deepseek-ai/dsh");
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","version":"0.2.2-rc.5","bin":{"dsh":"cli.js"}}"#,
        )
        .unwrap();
        fs::write(package.join("cli.js"), "").unwrap();
        let (rows, tools) = scan_at(&roots, |_| false);
        assert!(tools.is_empty());
        let dsh = rows.iter().find(|r| r.id == "deepSeekHarness").unwrap();
        assert!(dsh.needs_node && dsh.installed && dsh.using_system);
        assert_eq!(dsh.installed_version.as_deref(), Some("0.2.2-rc.5"));
        let (rows, tools) = scan_at(&roots, |_| true);
        assert_eq!(tools.len(), 1);
        assert!(!rows.iter().any(|r| r.needs_node));
        assert_eq!(
            std::path::Path::new(&tools[0].entry),
            package.join("cli.js")
        );
        fs::remove_file(package.join("cli.js")).unwrap();
        assert!(crate::installer::tool_program(&tools[0]).is_err());
        assert!(scan_at(&roots, |_| true).1.is_empty());
    }

    #[test]
    fn every_supported_tool_has_one_local_icon() {
        let assets =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src/assets/agents");
        for (id, ..) in TOOLS.iter().filter(|(id, ..)| crate::chat::supports(id)) {
            let count = ["svg", "png"]
                .iter()
                .filter(|ext| assets.join(format!("{id}.{ext}")).is_file())
                .count();
            assert_eq!(count, 1, "{id} 需要唯一的本地图标");
        }
    }
}
