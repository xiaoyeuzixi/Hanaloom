use std::sync::LazyLock;

/// 逐步回复暂扣末尾可能尚未收齐的连接信息，完整后替换再交给界面。
pub(super) fn redact_reply(input: &str, sensitive: &[&str], partial: bool) -> String {
    let mut text = input.to_owned();
    for value in sensitive.iter().filter(|value| !value.is_empty()) {
        if text.contains(value) {
            text = text.replace(value, "[已隐藏连接信息]");
        }
    }
    if partial {
        let suffix = sensitive
            .iter()
            .flat_map(|value| value.char_indices().skip(1).map(|(end, _)| &value[..end]))
            .filter(|prefix| text.ends_with(prefix))
            .map(str::len)
            .max()
            .unwrap_or_default();
        text.truncate(text.len() - suffix);
    }
    text
}

/// 先完整脱敏再截断，避免截断后漏掉半个密钥；不向用户暴露原始网络地址。
pub(super) fn redact(input: &str, secret: &str, endpoint: &str) -> String {
    scrub(input, &[secret, endpoint])
        .chars()
        .rev()
        .take(1000)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

fn scrub(input: &str, sensitive: &[&str]) -> String {
    let mut value = input.to_owned();
    for &sensitive in sensitive {
        if !sensitive.is_empty() {
            value = value.replace(sensitive, "[连接信息]");
        }
    }
    static PRIVATE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?i)(?:https?|file)://[^\s"<>`]+|(?:sk-|ghp_|github_pat_)[a-z0-9_-]+|bearer\s+[^\s",]+"#,
        )
        .expect("固定脱敏表达式有效")
    });
    value = PRIVATE.replace_all(&value, "[连接信息]").into_owned();
    if let Ok(home) = crate::native::user_home() {
        value = value.replace(&home.to_string_lossy().replace('\\', "\\\\"), "[用户目录]");
        value = value.replace(home.to_string_lossy().as_ref(), "[用户目录]");
        value = value.replace(&home.to_string_lossy().replace('\\', "/"), "[用户目录]");
    }
    value
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// 只处理公开命令、路径与文本回执。先移除控制序列和凭据，再按字符保留首尾。
pub(crate) fn activity_text(input: &str, sensitive: &[&str]) -> String {
    static ANSI: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))").unwrap()
    });
    static SECRETS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r#"(?im)-----BEGIN [^\n-]*PRIVATE KEY-----[\s\S]*?(?:-----END [^\n-]*PRIVATE KEY-----|\z)|[^\r\n]*(?:authorization\s*[:=]|(?:api[_-]?key|token|password|passwd|secret|access[_-]?key|cookie|credential|private[_-]?key|session[_-]?id|reasoning_content|encrypted_content|thinking_signature)["']?\s*(?:[:=]|\s+["']?[^-\s]))[^\r\n]*"#,
    ).unwrap()
    });
    let text = scrub(&ANSI.replace_all(input, ""), sensitive);
    let clean = SECRETS.replace_all(&text, "[已隐藏敏感内容]");
    let text = clean.trim();
    const LIMIT: usize = 24000;
    if let Some((head, _)) = text.char_indices().nth(LIMIT * 3 / 4)
        && let Some((tail, _)) = text.char_indices().rev().nth(LIMIT / 4 - 1)
        && head < tail
    {
        return format!(
            "{}\n… 内容较长，已省略中间部分 …\n{}",
            &text[..head],
            &text[tail..]
        );
    }
    text.to_owned()
}

/// 终端的栈帧往往比故障原因长。提取故障行，避免把内部源码位置作为模型回执。
pub(super) fn exit_detail(stderr: &str) -> String {
    let lines = stderr
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("at ")
                && !line.starts_with("file://")
                && !line.starts_with("Node.js v")
                && !line.bytes().all(|b| matches!(b, b'^' | b'~' | b' '))
        })
        .collect::<Vec<_>>();
    if let Some(line) = lines.iter().rev().find(|line| {
        let lower = line.to_ascii_lowercase();
        [
            "error:",
            "error [",
            "failed:",
            "error(",
            "error 206",
            "错误",
            "失败",
        ]
        .iter()
        .any(|key| lower.contains(key))
    }) {
        return (*line).to_owned();
    }
    if lines.is_empty() {
        return "启动失败，未返回可用的诊断信息。".into();
    }
    lines[lines.len().saturating_sub(3)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::redact_reply;

    #[test]
    fn bare_protocol_in_a_plan_keeps_markdown_and_real_addresses_stay_private() {
        let plan = "双击 `index.html`，以 `file://` 离线打开。";
        assert_eq!(super::activity_text(plan, &[]), plan);
        assert_eq!(
            super::activity_text(
                "地址 `file:///private/demo.html` 和 `https://example.invalid/api` 不公开",
                &[]
            ),
            "地址 `[连接信息]` 和 `[连接信息]` 不公开"
        );
    }

    #[test]
    fn activity_hides_credentials_before_shortening_and_retains_file_context() {
        let text = super::activity_text(
            &format!(
                "读取 main.ts\nAuthorization: Bearer abcdef\n$env:OPENAI_API_KEY = 'private'\n{{\"password\":\"hidden\"}}\n\
             \u{1b}[32m通过\u{1b}[0m\n{}连接样例\n结束",
                "文".repeat(28000)
            ),
            &["连接样例"],
        );
        for secret in ["abcdef", "private", "hidden", "连接样例", "\u{1b}"] {
            assert!(!text.contains(secret));
        }
        assert!(
            text.contains("通过") && text.starts_with("读取 main.ts") && text.ends_with("结束")
        );
        assert!(text.contains("已省略") && text.chars().count() < 24100);
    }

    #[test]
    fn streamed_reply_hides_both_partial_and_complete_connection_details() {
        let private = ["密钥样例", "http://localhost:1234", "fixture-token"];
        assert_eq!(redact_reply("公开文本密钥", &private, true), "公开文本");
        assert_eq!(
            redact_reply("继续密钥样例，接着写 http://loc", &private, true),
            "继续[已隐藏连接信息]，接着写 "
        );
        assert_eq!(
            redact_reply(
                "继续地址 http://localhost:1234 fixture-token",
                &private,
                false
            ),
            "继续地址 [已隐藏连接信息] [已隐藏连接信息]"
        );
    }
}
