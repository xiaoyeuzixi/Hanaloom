use super::events::{Format, exit_code, tool_failed};
use hanaloom_core::{StepPhase, ToolActivity};
use regex::Regex;
use serde_json::Value;
use std::{borrow::Cow, collections::HashMap, sync::LazyLock};

/// 并行调用按原生标识关联。摘要和供本机查看的明细分别处理。
#[derive(Default)]
pub(super) struct ToolProgress {
    pending: HashMap<String, String>,
}

fn name(value: &Value) -> &str {
    ["name", "tool", "toolName", "tool_name"]
        .iter()
        .find_map(|key| value[key].as_str())
        .unwrap_or("工具")
}

fn id(value: &Value) -> Option<&str> {
    ["tool_use_id", "toolCallId", "callId", "tool_id", "id"]
        .iter()
        .find_map(|key| value[key].as_str())
}

fn label(name: &str, input: &Value) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
    let file = ["file_path", "filePath", "path", "filename", "target_file"]
        .iter()
        .find_map(|key| input[key].as_str())
        .and_then(|path| {
            path.trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
        })
        .filter(|file| !file.is_empty());
    match file {
        Some(file) => format!(
            "{name} · {}",
            file.chars()
                .filter(|c| !c.is_control())
                .take(100)
                .collect::<String>()
        ),
        None => name,
    }
}

/// 只接受直接启动，或给变量赋予字面路径后立即调用同一变量。单独提到文件名不算启动。
fn browser_action(body: &str) -> Option<&'static str> {
    static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)^\$(edge|chrome)\s*=\s*(?:'([^'\r\n]+)'|"([^"$`\r\n]+)")[ \t]*(?:;|\r?\n)\s*&\s*\$(edge|chrome)(?:\s|;|$)"#,
        )
        .expect("浏览器路径赋值与调用")
    });
    let path = if let Some(parts) = ASSIGN.captures(body) {
        if !parts[1].eq_ignore_ascii_case(&parts[4]) {
            return None;
        }
        parts.get(2).or_else(|| parts.get(3))?.as_str()
    } else {
        let call = body.strip_prefix('&').map(str::trim_start);
        let command = call.unwrap_or(body);
        if let Some(quote @ ('\'' | '"')) = command.chars().next() {
            let (path, tail) = command[1..].split_once(quote)?;
            if (call.is_none() && (quote == '\'' || tail.trim().is_empty()))
                || (!tail.is_empty() && !tail.starts_with(char::is_whitespace))
                || path.contains(['$', '`'])
            {
                return None;
            }
            path
        } else {
            command.split_ascii_whitespace().next()?
        }
    };
    let file = path.rsplit(['/', '\\']).next()?;
    if path != file
        && !matches!(
            path.as_bytes(),
            [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
        )
    {
        return None;
    }
    if file.eq_ignore_ascii_case("msedge.exe") {
        Some("启动 Microsoft Edge")
    } else if file.eq_ignore_ascii_case("chrome.exe") {
        Some("启动 Google Chrome")
    } else {
        None
    }
}

/// 只识别外层 Shell 后的首条命令。参数、脚本正文和重定向内容不进入摘要。
fn command_body(command: &str) -> &str {
    static SHELL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)^(?:["'][^"'\r\n]*[/\\]|[^\s"']*[/\\]|["'])?(?:powershell|pwsh|cmd|bash|zsh|sh)(?:\.exe)?["']?(?:\s+[-/][a-z]+)*?\s+(?:-command|-lc|-c|/c)\s+"#,
        )
        .expect("固定的 Shell 前缀表达式")
    });
    let command = command.trim_start();
    SHELL.find(command).map_or(command, |m| {
        let body = command[m.end()..].trim();
        for quote in ['"', '\''] {
            if let Some(inner) = body.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) {
                return inner.trim_start();
            }
        }
        body
    })
}

fn command_action(command: &str) -> &'static str {
    let body = command_body(command);
    if let Some(action) = browser_action(body) {
        return action;
    }
    let mut parts = body
        .trim_start_matches(['\'', '"', '&', ' '])
        .split_ascii_whitespace()
        .map_while(|s| {
            (s.len() <= 256).then(|| s.trim_matches(['\'', '"', ';']).to_ascii_lowercase())
        });
    let program = parts.next().unwrap_or_default();
    let program = program.rsplit(['/', '\\']).next().unwrap_or_default();
    let program = program
        .strip_suffix(".exe")
        .or_else(|| program.strip_suffix(".cmd"))
        .unwrap_or(program);
    let verb = parts.next().unwrap_or_default();
    match (program, verb.as_str()) {
        ("npm", "view" | "info" | "show" | "list" | "ls") => "查询 npm 依赖",
        ("npm" | "pnpm" | "yarn", "install" | "i" | "ci" | "add") => "安装依赖",
        ("npm" | "pnpm" | "yarn", "run") => match parts.next().as_deref() {
            Some("test") => "运行测试",
            Some("build") => "构建项目",
            _ => "运行项目脚本",
        },
        ("npm" | "pnpm" | "yarn" | "cargo", "test") | ("node", "--test") | ("pytest", _) => {
            "运行测试"
        }
        ("cargo" | "pnpm" | "yarn", "build") => "构建项目",
        ("get-content" | "cat" | "type" | "head" | "tail", _) => "读取文件",
        ("set-content" | "add-content" | "out-file" | "tee" | "apply_patch", _) => "写入文件",
        ("get-childitem" | "ls" | "dir" | "find", _) => "查看目录",
        ("select-string" | "rg" | "grep" | "findstr", _) => "搜索文件",
        ("git", "diff" | "status") => "检查代码变更",
        ("curl" | "wget" | "invoke-webrequest" | "invoke-restmethod", _) => "发送网络请求",
        ("node" | "python" | "python3" | "py", _) => "运行脚本",
        _ => "执行本地命令",
    }
}

fn step_result(action: &str, item: &Value) -> String {
    let output = item["aggregated_output"]
        .as_str()
        .or_else(|| item["content"].as_str())
        .or_else(|| item["result"].as_str())
        .map(Cow::Borrowed)
        .unwrap_or_else(|| {
            Cow::Owned(
                item["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "text")
                    .filter_map(|block| block["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        });
    // Harness 的 completed 表示工具已返回，命令状态由末行标记补充。
    let shell = matches!(action, "pwsh" | "bash" | "shell") && item["type"] == "tool_result";
    let marker = if shell {
        output.trim_end().lines().next_back().unwrap_or_default()
    } else {
        ""
    };
    let exit = exit_code(item)
        .or_else(|| {
            marker
                .strip_prefix("[exit code: ")?
                .strip_suffix(']')?
                .parse()
                .ok()
        })
        .or_else(|| {
            // Claude 把失败代码放在回执首行。普通标准输出中的同名文字没有状态含义。
            if !matches!(action, "PowerShell" | "Bash") || item["is_error"] != true {
                return None;
            }
            output
                .lines()
                .next()?
                .trim()
                .strip_prefix("Exit code ")?
                .parse()
                .ok()
        });
    if marker.starts_with("[still running after ") {
        return format!("{action} · 已转入后台运行");
    }
    if marker.starts_with("[killed by signal: ") || marker.starts_with("[timed out after ") {
        return format!("{action}失败 · 命令被中断");
    }
    // Windows 的同一个进程状态可按有符号或无符号整数返回。只认结构化退出码。
    if matches!(action, "启动 Microsoft Edge" | "启动 Google Chrome")
        && matches!(exit_code(item), Some(2_147_483_651 | -2_147_483_645))
    {
        return format!("{action}失败 · Windows 异常退出码 0x80000003");
    }
    if !tool_failed(item) && exit.is_none_or(|code| code == 0) {
        if exit == Some(0)
            || item["success"] == true
            || item["is_error"] == false
            || (shell && item["status"] == "completed" && !output.is_empty())
        {
            return format!("{action} · 执行成功");
        }
        return format!("{action} · 步骤结束");
    }
    let mut result = format!("{action}失败");
    if let Some(code) = exit {
        result.push_str(&format!(" · 退出码 {code}"));
    }
    // 仅信任常见诊断格式中的独立错误码，不透传输出行或猜测网络故障归属。
    if let Some(reason) = output.lines().find_map(|line| {
        let diagnostic = line.trim();
        if diagnostic.starts_with("fatal: your current branch '") && diagnostic.ends_with("does not have any commits yet") {
            return Some("新仓库还没有提交记录");
        }
        if diagnostic.contains("wsl.exe --install --no-distribution") || diagnostic.starts_with("WSL_E_DEFAULT_DISTRO_NOT_FOUND") {
            return Some("WSL 不可用，请用 PowerShell");
        }
        if diagnostic.contains("MethodInvocationNotSupportedInConstrainedLanguage")
            || diagnostic.contains("Method invocation is supported only on core types in this language mode")
            || diagnostic.contains("在此语言模式下仅支持核心类型的方法调用") {
            return Some("当前 PowerShell 权限不支持此方法");
        }
        if diagnostic.starts_with("Failed to create unified exec process: CreateProcessAsUserW failed: 5 ")
            || diagnostic.starts_with("Error: spawn ") && diagnostic.ends_with(" EACCES")
            || diagnostic.starts_with("Error: spawn ") && diagnostic.ends_with(" EPERM") {
            return Some("Windows 拒绝启动该程序");
        }
        if matches!(action, "PowerShell" | "Bash") && item["is_error"] == true {
            if line.starts_with("Command contains malformed syntax that cannot be parsed:") {
                return Some("PowerShell 语法错误");
            }
            if line.starts_with("Command spawns a nested PowerShell process")
                || line.contains("requires approval:")
                || (line.contains("Access to the path") && line.ends_with("is denied."))
            {
                return Some("操作被拒绝");
            }
        }
        static PARSER: LazyLock<Regex> = LazyLock::new(|| Regex::new(
            r"^\s*(?:\x1b\[[0-9;]*m)*(?:\+?\s*(?:CategoryInfo|FullyQualifiedErrorId)\s*:\s*)?ParserError\b",
        ).expect("PowerShell 诊断格式"));
        if PARSER.is_match(line) {
            let code = output.lines().find_map(|s| {
                let (key, value) = s.split_once(':')?;
                (key.trim_matches([' ', '\t', '+']) == "FullyQualifiedErrorId").then(|| value.trim())
            });
            return Some(match code {
                Some("UnexpectedToken") => "PowerShell 语法错误（UnexpectedToken）",
                Some("MissingEndParenthesisInExpression") => "PowerShell 表达式缺少右括号",
                Some("TerminatorExpectedAtEndOfString") => "PowerShell 字符串缺少结束引号",
                _ => "PowerShell 语法错误",
            });
        }
        let rest = [
            "npm error code ",
            "npm ERR! code ",
            "Error: spawn ",
            "Error: ",
        ]
        .iter()
        .find_map(|prefix| line.trim_start().strip_prefix(prefix))?;
        match rest.split_ascii_whitespace().next()?.trim_end_matches(':') {
            "ENOTCACHED" => Some("离线缓存未命中（ENOTCACHED）"),
            "EPERM" | "EACCES" => Some("操作被拒绝"),
            "ENOENT" => Some("找不到文件或程序"),
            "ENOTFOUND" | "EAI_AGAIN" => Some("域名解析失败"),
            "ETIMEDOUT" => Some("操作超时"),
            _ => None,
        }
    }) {
        result.push_str(&format!(" · {reason}"));
    }
    result
}

impl ToolProgress {
    fn start(&mut self, id: Option<&str>, name: &str, input: &Value) -> String {
        self.begin(id, "正在调用 ", label(name, input))
    }

    fn begin(&mut self, id: Option<&str>, prefix: &str, label: String) -> String {
        if let Some(id) = id {
            self.pending.insert(id.into(), label.clone());
        }
        format!("{prefix}{label}{}", self.remaining())
    }

    fn finish(&mut self, id: Option<&str>, fallback: &str, item: &Value) -> String {
        let action = id
            .and_then(|id| self.pending.remove(id))
            .unwrap_or_else(|| label(fallback, &Value::Null));
        let result = step_result(&action, item);
        if self.pending.is_empty() {
            format!("{result}；等待 Agent 下一步…")
        } else {
            format!("{result}；还有 {} 项工具在执行", self.pending.len())
        }
    }

    fn remaining(&self) -> String {
        if self.pending.len() > 1 {
            format!("（{} 项工具执行中）", self.pending.len())
        } else {
            String::new()
        }
    }

    pub(super) fn events(&mut self, format: Format, event: &Value) -> Vec<String> {
        let kind = event["type"].as_str().unwrap_or("");
        match (format, kind) {
            (Format::Claude | Format::CodeBuddy | Format::Qwen, "assistant" | "user") => {
                event["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|block| match block["type"].as_str()? {
                        "tool_use" => Some(self.start(id(block), name(block), &block["input"])),
                        "tool_result" => {
                            let confirmed;
                            let result = if matches!(format, Format::Claude)
                                && block.get("is_error").is_none()
                                && !tool_failed(block)
                                && (event["tool_use_result"]["filePath"].is_string()
                                    || event["tool_use_result"]["file"].is_object())
                                && !tool_failed(&event["tool_use_result"])
                            {
                                // Claude 的文件回执可能省略 is_error，成功元数据在事件外层。
                                confirmed = serde_json::json!({"success":true});
                                &confirmed
                            } else {
                                block
                            };
                            Some(self.finish(id(block), name(block), result))
                        }
                        _ => None,
                    })
                    .collect()
            }
            (Format::Codex | Format::Native, "item.started" | "item.completed") => {
                let item = &event["item"];
                let (prefix, action) = match item["type"].as_str() {
                    Some("command_execution") => (
                        "正在",
                        command_action(item["command"].as_str().unwrap_or_default()),
                    ),
                    Some("file_change") => ("正在", "修改文件"),
                    Some("mcp_tool_call") => {
                        ("正在调用 ", item["tool"].as_str().unwrap_or("MCP 工具"))
                    }
                    Some("web_search") => ("正在", "联网搜索"),
                    _ => return vec![],
                };
                vec![if kind == "item.started" {
                    let input = if item["type"] == "file_change" {
                        item
                    } else {
                        &Value::Null
                    };
                    self.begin(id(item), prefix, label(action, input))
                } else {
                    self.finish(id(item), action, item)
                }]
            }
            (Format::Copilot, "tool.execution_start" | "tool.execution_complete") => {
                let data = &event["data"];
                vec![if kind == "tool.execution_start" {
                    self.start(id(data), name(data), &data["arguments"])
                } else {
                    self.finish(id(data), name(data), data)
                }]
            }
            (
                Format::Native | Format::Pi | Format::Gemini,
                "tool_call" | "tool_use" | "tool_execution_start",
            ) => {
                let input = ["arguments", "args", "input", "parameters"]
                    .iter()
                    .find_map(|key| event.get(key))
                    .unwrap_or(&Value::Null);
                vec![self.start(id(event), name(event), input)]
            }
            (
                Format::Native | Format::Pi | Format::Gemini,
                "tool_result" | "tool_execution_end",
            ) => {
                vec![self.finish(id(event), name(event), event)]
            }
            (Format::OpenCode, "tool_use") => {
                let part = &event["part"];
                let state = &part["state"];
                let key = part["callID"].as_str().or_else(|| id(part));
                vec![if matches!(
                    state["status"].as_str(),
                    Some("completed" | "failed" | "error")
                ) {
                    self.finish(key, name(part), state)
                } else {
                    self.start(key, name(part), &state["input"])
                }]
            }
            _ => vec![],
        }
    }
}

/// 只接收已识别的工具事件。图片、未公开的推理字段、环境变量和完整参数对象均不入库。
pub(super) fn details(
    format: Format,
    event: &Value,
    labels: Vec<String>,
    sensitive: &[&str],
) -> Vec<ToolActivity> {
    if labels.is_empty() {
        return Vec::new();
    }
    let blocks = match format {
        Format::Claude | Format::CodeBuddy | Format::Qwen => event["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| matches!(b["type"].as_str(), Some("tool_use" | "tool_result")))
            .collect(),
        Format::Copilot => vec![&event["data"]],
        Format::OpenCode => vec![&event["part"]],
        _ => vec![event.get("item").unwrap_or(event)],
    };
    let clean = |v: &str| super::diagnostics::activity_text(v, sensitive);
    blocks
        .into_iter()
        .zip(labels)
        .filter_map(|(block, label)| {
            // Hanaloom 自有工具由服务端写入唯一可信回执，避免 Codex 再记一遍。
            if block["type"] == "mcp_tool_call" && block["server"] == "hanaloom" {
                return None;
            }
            let body = block
                .get("state")
                .filter(|s| s.is_object())
                .unwrap_or(block);
            let input = ["input", "arguments", "args", "parameters"]
                .iter()
                .find_map(|k| body.get(k))
                .unwrap_or(body);
            let phase = if label.starts_with("正在") {
                StepPhase::Started
            } else if tool_failed(body) || label.contains("失败") {
                StepPhase::Failed
            } else {
                StepPhase::Completed
            };
            let changes = body["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| {
                    Some(format!(
                        "{} {}",
                        c["kind"].as_str().unwrap_or(""),
                        c["path"].as_str()?
                    ))
                })
                .collect::<Vec<_>>()
                .join("\n");
            let request = [
                "command",
                "cmd",
                "query",
                "path",
                "filePath",
                "file_path",
                "filename",
                "target_file",
                "pattern",
                "entry",
            ]
            .iter()
            .find_map(|k| input[k].as_str())
            .unwrap_or(&changes);
            let request = if body["type"] == "command_execution" {
                command_body(request)
            } else {
                request
            };
            let output = [
                &body["aggregated_output"],
                &body["error"]["message"],
                &body["error"],
                &body["output"],
                &body["content"],
                &body["result"]["content"],
                &body["result"]["output"],
                &body["result"],
                &body["stdout"],
                &body["stderr"],
            ]
            .into_iter()
            .find_map(|value| {
                if let Some(value) = value.as_str().filter(|s| !s.is_empty()) {
                    return Some(value.to_owned());
                }
                let text = value
                    .as_array()?
                    .iter()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                (!text.is_empty()).then_some(text)
            })
            .unwrap_or_default();
            Some(ToolActivity {
                call: clean(id(block).or_else(|| block["callID"].as_str()).unwrap_or(""))
                    .chars()
                    .take(160)
                    .collect(),
                phase,
                label: clean(&label),
                input: clean(request),
                output: clean(&output),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn windows_failures_show_actionable_causes_without_leaking_paths() {
        for (stderr, cause) in [
            (
                "fatal: your current branch 'private' does not have any commits yet",
                "新仓库还没有提交记录",
            ),
            ("wsl.exe --install --no-distribution", "WSL 不可用"),
            (
                "FullyQualifiedErrorId : MethodInvocationNotSupportedInConstrainedLanguage",
                "当前 PowerShell 权限",
            ),
            (
                "Failed to create unified exec process: CreateProcessAsUserW failed: 5 (拒绝访问。) | cwd=private",
                "Windows 拒绝启动",
            ),
        ] {
            let error = step_result(
                "运行命令",
                &json!({"exit_code":1,"aggregated_output":stderr}),
            );
            assert!(
                error.contains(cause) && error.contains("退出码 1") && !error.contains("private")
            );
            assert!(
                !step_result(
                    "运行命令",
                    &json!({"exit_code":0,"aggregated_output":stderr})
                )
                .contains(cause)
            );
        }
    }

    #[test]
    fn local_details_link_each_call_and_display_only_public_text() {
        let mut tools = ToolProgress::default();
        let event = json!({"type":"item.completed","item":{
            "id":"call-1","type":"command_execution","command":r#""C:\\Apps\\pwsh.exe" -Command "Get-Content index.html""#,
            "aggregated_output":"file not found\nBearer secret", "exit_code":1,
            "reasoning":"private", "environment":{"KEY":"private"}
        }});
        let steps = details(
            Format::Codex,
            &event,
            tools.events(Format::Codex, &event),
            &[],
        );
        assert_eq!(steps[0].call, "call-1");
        assert_eq!(steps[0].input, "Get-Content index.html");
        assert_eq!(steps[0].phase, StepPhase::Failed);
        assert!(steps[0].output.contains("file not found") && !steps[0].output.contains("secret"));
        assert!(!serde_json::to_string(&steps).unwrap().contains("private"));
        let event = json!({"type":"item.completed","item":{"type":"mcp_tool_call","server":"hanaloom","tool":"team_save","arguments":{"prompt":"private"}}});
        assert!(
            details(
                Format::Codex,
                &event,
                tools.events(Format::Codex, &event),
                &[]
            )
            .is_empty()
        );
        let event = json!({"type":"assistant","message":{"content":[
            {"type":"thinking","text":"private"},
            {"type":"tool_use","id":"a","name":"Read","input":{"file_path":"view.ts"}},
            {"type":"tool_use","id":"b","name":"Bash","input":{"command":"npm test"}}
        ]}});
        let steps = details(
            Format::Claude,
            &event,
            tools.events(Format::Claude, &event),
            &[],
        );
        assert_eq!(steps[0].input, "view.ts");
        assert_eq!(steps[1].input, "npm test");
    }

    #[test]
    fn codex_browser_launch_requires_an_invocation_and_does_not_echo_paths() {
        for command in [
            r#"pwsh.exe -Command "$edge = 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe'; & $edge --headless private""#,
            r#"& 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe' private"#,
            r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --headless"#,
            "msedge.exe --headless",
        ] {
            assert_eq!(command_action(command), "启动 Microsoft Edge");
        }
        let mut progress = ToolProgress::default();
        let command = r#"$chrome = "C:\Program Files\Google\Chrome\Application\chrome.exe"; & $Chrome --headless private"#;
        let start = json!({"type":"item.started","item":{
            "id":"browser","type":"command_execution","command":command
        }});
        assert_eq!(
            progress.events(Format::Codex, &start),
            ["正在启动 Google Chrome"]
        );
        let end = json!({"type":"item.completed","item":{
            "id":"browser","type":"command_execution","exit_code":1,
            "aggregated_output":"private msedge.exe 0x80000003"
        }});
        assert_eq!(
            progress.events(Format::Codex, &end),
            ["启动 Google Chrome失败 · 退出码 1；等待 Agent 下一步…"]
        );
        for command in [
            "echo msedge.exe",
            "Get-Content 'C:\\Program Files\\chrome.exe'",
            "# & 'C:\\private\\msedge.exe'",
            "'C:\\private\\chrome.exe'",
            "$edge = 'C:\\private\\msedge.exe'",
            "$edge = 'C:\\private\\msedge.exe'; & $chrome",
            "$edge = 'C:\\private\\msedge.exe'; echo '& $edge'",
            "$edge = 'C:\\private\\msedge.exe'; & $edgeOther",
            "pwsh -Command \"Write-Output 'chrome.exe'\"",
        ] {
            assert!(!command_action(command).starts_with("启动"));
        }
    }

    #[test]
    fn browser_exception_requires_the_structured_windows_exit_code() {
        for code in [2_147_483_651_i64, -2_147_483_645] {
            let item = json!({"exit_code":code,"aggregated_output":"private"});
            assert_eq!(
                step_result("启动 Microsoft Edge", &item),
                "启动 Microsoft Edge失败 · Windows 异常退出码 0x80000003"
            );
            assert!(!step_result("读取文件", &item).contains("Windows 异常"));
        }
        let output = json!({"exit_code":0,"aggregated_output":"msedge.exe 0x80000003"});
        assert_eq!(
            step_result("执行本地命令", &output),
            "执行本地命令 · 执行成功"
        );
    }

    #[test]
    fn claude_powershell_uses_the_error_envelope_and_never_echoes_command_output() {
        for content in [
            json!(
                "Exit code 1\r\nprivate\r\n + CategoryInfo : ParserError: ()\r\n + FullyQualifiedErrorId : UnexpectedToken"
            ),
            json!([{"type":"text","text":"Exit code 1\nprivate"},{"type":"text","text":"ParserError: ()\n + FullyQualifiedErrorId : UnexpectedToken"}]),
        ] {
            let item = json!({"type":"tool_result","is_error":true,"content":content});
            assert_eq!(
                step_result("PowerShell", &item),
                "PowerShell失败 · 退出码 1 · PowerShell 语法错误（UnexpectedToken）"
            );
        }
        let item = json!({"type":"tool_result","is_error":false,"content":"Exit code 1\nprivate"});
        assert_eq!(step_result("PowerShell", &item), "PowerShell · 执行成功");
        let item = json!({"type":"tool_result","is_error":true,"content":"Exit code 9"});
        assert_eq!(step_result("Read", &item), "Read失败");
    }

    #[test]
    fn claude_file_metadata_confirms_success_without_overwriting_errors() {
        let mut progress = ToolProgress::default();
        for failed in [false, true] {
            progress.events(
                Format::Claude,
                &json!({"type":"assistant","message":{"content":[
                    {"type":"tool_use","name":"Write","id":"one","input":{"file_path":"x.js"}}
                ]}}),
            );
            let mut event = json!({"type":"user","message":{"content":[
                {"type":"tool_result","tool_use_id":"one","content":"private"}
            ]},"tool_use_result":{"type":"create","filePath":"private/x.js"}});
            if failed {
                event["message"]["content"][0]["is_error"] = json!(true);
            }
            let steps = progress.events(Format::Claude, &event);
            assert_eq!(steps[0].contains("执行成功"), !failed);
            assert_eq!(steps[0].contains("失败"), failed);
            assert!(!steps[0].contains("private"));
        }
    }

    #[test]
    fn powershell_diagnostic_exposes_the_reason_without_the_command() {
        let step = step_result(
            "执行命令",
            &json!({"exitCode":1,"aggregated_output":"ParserError: \nLine 2: private-input"}),
        );
        assert!(
            step.contains("语法错误")
                && step.contains("退出码 1")
                && !step.contains("private-input")
        );
    }

    #[test]
    fn harness_completed_keeps_the_shell_exit_marker_scoped_to_terminal_results() {
        let mut progress = ToolProgress::default();
        progress.events(
            Format::Native,
            &json!({"type":"tool_call","callId":"1","tool":"pwsh"}),
        );
        let event = json!({"type":"tool_result","callId":"1","status":"completed",
            "result":"[stderr]\nprivate\n    + CategoryInfo          : ParserError: (:) []\r\n + FullyQualifiedErrorId : UnexpectedToken\r\n[exit code: 1]\r\n\r\n"});
        assert_eq!(
            progress.events(Format::Native, &event),
            ["pwsh失败 · 退出码 1 · PowerShell 语法错误（UnexpectedToken）；等待 Agent 下一步…"]
        );
        assert_eq!(step_result("read", &event), "read · 步骤结束");
        assert_eq!(
            step_result(
                "pwsh",
                &json!({"type":"tool_result","result":"[exit code: 2]\nok"})
            ),
            "pwsh · 步骤结束"
        );
    }

    #[test]
    fn parallel_claude_results_keep_names_and_failures_without_payloads() {
        let mut progress = ToolProgress::default();
        let started = progress.events(Format::Claude, &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"one","name":"Read","input":{"file_path":"C:\\images\\参考.png"}},
            {"type":"tool_use","id":"two","name":"Bash","input":{"command":"do-not-record-secret"}}
        ]}}));
        assert_eq!(started[0], "正在调用 Read · 参考.png");
        assert!(started[1].contains("2 项工具"));
        assert!(!started[1].contains("secret"));
        let finished = progress.events(Format::Claude, &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"two","is_error":true,"content":"private-error"},
            {"type":"tool_result","tool_use_id":"one","content":"private-image"}
        ]}}));
        assert!(finished[0].contains("Bash失败"));
        assert!(finished[0].contains("还有 1 项工具"));
        assert_eq!(
            finished[1],
            "Read · 参考.png · 步骤结束；等待 Agent 下一步…"
        );
        assert!(!finished.concat().contains("private"));
    }

    #[test]
    fn codex_parallel_commands_keep_action_without_exposing_arguments_or_output() {
        let mut progress = ToolProgress::default();
        let start = |id: &str, command: &str| json!({"type":"item.started","item":{"id":id,"type":"command_execution","command":command}});
        let npm = start(
            "query",
            r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoProfile -Command "npm.cmd view three version --registry private""#,
        );
        assert_eq!(progress.events(Format::Codex, &npm), ["正在查询 npm 依赖"]);
        let read = start("read", "/bin/bash -lc 'cat private.txt'");
        assert_eq!(
            progress.events(Format::Codex, &read),
            ["正在读取文件（2 项工具执行中）"]
        );
        let failed = json!({"type":"item.completed","item":{
            "id":"query","type":"command_execution","status":"completed","exit_code":1,
            "aggregated_output":"npm error code ENOTCACHED\nprivate"
        }});
        assert_eq!(
            progress.events(Format::Codex, &failed),
            ["查询 npm 依赖失败 · 退出码 1 · 离线缓存未命中（ENOTCACHED）；还有 1 项工具在执行"]
        );
        let done = json!({"type":"item.completed","item":{
            "id":"read","type":"command_execution","exit_code":0,"aggregated_output":"npm error code ENOTCACHED"
        }});
        assert_eq!(
            progress.events(Format::Codex, &done),
            ["读取文件 · 执行成功；等待 Agent 下一步…"]
        );
    }

    #[test]
    fn codex_lone_result_does_not_infer_action_from_argument_or_cause_from_arbitrary_text() {
        let mut progress = ToolProgress::default();
        let event = json!({"type":"item.completed","item":{
            "type":"command_execution","status":"failed","command":"echo 'npm view private'",
            "aggregated_output":"private text mentions ENOTCACHED and EPERM"
        }});
        assert_eq!(
            progress.events(Format::Codex, &event),
            ["执行本地命令失败；等待 Agent 下一步…"]
        );
        assert!(
            progress
                .events(
                    Format::Codex,
                    &json!({"type":"item.completed","item":{"type":"reasoning","text":"private"}})
                )
                .is_empty()
        );
    }
}
