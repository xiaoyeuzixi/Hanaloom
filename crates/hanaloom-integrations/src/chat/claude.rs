use hanaloom_core::PermissionMode;
use serde_json::Value;
use std::process::Command;

/// 预批准终端调用不改变内置工具目录。范围由外层受限进程统一执行。
pub(super) fn configure(command: &mut Command, mode: &PermissionMode, network: bool) {
    if cfg!(windows) {
        command
            .env("CLAUDE_CODE_USE_POWERSHELL_TOOL", "1")
            .args(["--settings", r#"{"defaultShell":"powershell"}"#]);
    }
    match mode {
        PermissionMode::ReadOnly => {
            command.args(["--permission-mode", "plan"]);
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
    exclude_tools(command, network);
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
