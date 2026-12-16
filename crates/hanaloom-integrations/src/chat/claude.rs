use hanaloom_core::PermissionMode;
use serde_json::Value;
use std::process::Command;

/// 默认只读仍使用计划模式。挂载团队通信后才用更窄的原生工具白名单替代它。
pub(super) fn configure(command: &mut Command, mode: &PermissionMode, network: bool) {
    let mut settings = serde_json::json!({});
    if cfg!(windows) {
        command.env("CLAUDE_CODE_USE_POWERSHELL_TOOL", "1");
        settings["defaultShell"] = "powershell".into();
    }
    match mode {
        PermissionMode::ReadOnly => {
            settings["permissions"]["defaultMode"] = "plan".into();
        }
        PermissionMode::Workspace => {
            command.args([
                "--permission-mode",
                "acceptEdits",
                "--allowedTools",
                if cfg!(windows) { "PowerShell" } else { "Bash" },
            ]);
        }
        PermissionMode::Full => {
            command.arg("--dangerously-skip-permissions");
        }
    }
    if settings != serde_json::json!({}) {
        command.arg("--settings").arg(settings.to_string());
    }
    exclude_tools(command, network);
}

/// Claude 的计划模式拒绝所有有副作用的 MCP 调用，包括发言和表态。
/// dontAsk 拒绝未获批准的操作，原生目录只保留读取和查找，不授予终端或编辑能力。
pub(super) fn allow_discussion(command: &mut Command, names: &[&str]) {
    let allowed = names
        .iter()
        .map(|name| format!("mcp__hanaloom__{name}"))
        .collect::<Vec<_>>()
        .join(",");
    command
        .args(["--permission-mode", "dontAsk", "--tools", "Read,Glob,Grep"])
        .arg("--allowedTools")
        .arg(allowed);
}

pub(super) fn exclude_tools(command: &mut Command, network: bool) {
    if cfg!(windows) || !network {
        let excluded = match (cfg!(windows), network) {
            (true, false) => "Bash,WebSearch,WebFetch",
            (true, true) => "Bash",
            _ => "WebSearch,WebFetch",
        };
        command.args(["--disallowedTools", excluded]);
    }
}

/// 只显示 CLI 确认过的实际工具。
pub(super) fn environment(event: &Value) -> Option<&'static str> {
    if event["type"] != "system" || event["subtype"] != "init" {
        return None;
    }
    let tools = event["tools"].as_array()?;
    let has = |name: &str| tools.iter().any(|tool| tool == name);
    Some(if has("PowerShell") && has("Edit") && has("Write") {
        "Claude Code 已就绪 · 文件读写与 PowerShell"
    } else if has("Bash") && has("Edit") && has("Write") {
        "Claude Code 已就绪 · 文件读写与终端"
    } else if tools.is_empty() {
        "Claude Code 未加载任何工具，无法操作项目"
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn workspace_keeps_native_tools() {
        let mut command = Command::new("claude");
        configure(&mut command, &PermissionMode::Workspace, true);
        let flags: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(flags.contains(&"acceptEdits"));
        assert!(flags.windows(2).any(|pair| pair
            == [
                "--allowedTools",
                if cfg!(windows) { "PowerShell" } else { "Bash" }
            ]));
        if cfg!(windows) {
            assert!(
                flags
                    .windows(2)
                    .any(|pair| pair == ["--disallowedTools", "Bash"])
            );
        }
        for forbidden in ["--tools", "--restricted", "--dangerously-skip-permissions"] {
            assert!(!flags.contains(&forbidden));
        }
        let event = json!({"type":"system","subtype":"init","tools":["Write","Edit","PowerShell"]});
        assert!(environment(&event).unwrap().contains("PowerShell"));
        assert!(environment(&json!({"type":"assistant","tools":[]})).is_none());
    }
}
