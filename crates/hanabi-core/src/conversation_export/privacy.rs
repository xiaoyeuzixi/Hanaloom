use crate::research::export::{literal, markdown_url};
use regex::{Captures, Regex};
use std::collections::HashSet;
use std::sync::LazyLock;
use url::Url;

const HIDDEN: &str = "〔已隐藏〕";
static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?ix)
        -----BEGIN\x20(?:[A-Z0-9\x20]+\x20)?PRIVATE\x20KEY-----[\s\S]*?(?:-----END\x20(?:[A-Z0-9\x20]+\x20)?PRIVATE\x20KEY-----|\z)
        |(?:sk-|github_pat_|gh[pousr]_)[a-z0-9_-]{6,}
        |(?:bearer|basic)[\x20\t]+[a-z0-9._~+/=-]+
        |(?:api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|password|passwd|secret|token|密钥|密码)["']?[\x20\t]*[:=：][\x20\t]*(?:"[^"\r\n]*"|'[^'\r\n]*'|[^\s,;，。}\]]+)
    "#).expect("固定凭据表达式有效")
});
static LOCATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?ix)
        (?:file:/+|[a-z]:[/\\]|\\\\|~/)[^\r\n"'<>|＊？！。，；）)\x60\]]*
        |(?P<web>[a-z][a-z0-9+.-]*://[^\s<>"'()，。；]+)
        |(?P<lead>^|[\s("'=<：，\x60])/[^\r\n"'<>|，。；）)\x60\]]+
    "#,
    )
    .expect("固定地址和路径表达式有效")
});

/// 只用于界面摘要，不转义文本。复制到 Markdown 时仍由导出规则处理。
pub(crate) fn hide_private_location(input: &str) -> String {
    let text = LOCATION.replace_all(input, HIDDEN);
    CREDENTIAL.replace_all(&text, HIDDEN).into_owned()
}

pub(super) struct Privacy {
    pub prompts: Vec<String>,
    pub service_hosts: HashSet<String>,
}

impl Privacy {
    pub fn public_link(&self, raw: &str) -> Option<String> {
        let url = Url::parse(raw).ok()?;
        let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
        // 链接带访问票据时整条隐藏。删掉签名后留下的地址可能指向另一份内容。
        if self.service_hosts.contains(&host)
            || !host.contains('.')
            || host.ends_with(".local")
            || host.ends_with(".internal")
            || host.ends_with(".localhost")
            || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| {
                ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified()
            })
            || url.query_pairs().any(|(key, _)| {
                let key = key.to_ascii_lowercase();
                [
                    "token",
                    "key",
                    "sig",
                    "secret",
                    "auth",
                    "password",
                    "credential",
                    "session",
                    "code",
                ]
                .iter()
                .any(|word| key.contains(word))
            })
        {
            return None;
        }
        let decoded = url::form_urlencoded::parse(raw.as_bytes())
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        if CREDENTIAL.is_match(&decoded) || self.prompts.iter().any(|p| decoded.contains(p)) {
            return None;
        }
        markdown_url(raw).ok()
    }

    fn clean(&self, input: &str) -> String {
        let mut text = input.replace("\r\n", "\n").replace('\r', "\n");
        for prompt in &self.prompts {
            text = text.replace(prompt, HIDDEN);
        }
        // 先处理完整地址，避免键值脱敏后把带票据的残缺链接当成公开来源。
        let text = LOCATION.replace_all(&text, |m: &Captures| {
            if let Some(raw) = m.name("web")
                && self.public_link(raw.as_str()).is_some()
            {
                return raw.as_str().to_owned();
            }
            format!("{}{HIDDEN}", m.name("lead").map_or("", |v| v.as_str()))
        });
        CREDENTIAL
            .replace_all(&text, HIDDEN)
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect()
    }

    pub fn label(&self, input: &str) -> String {
        literal(&self.clean(input))
    }

    pub fn body(&self, input: &str) -> String {
        let clean = self.clean(input);
        let mut output = Vec::new();
        let mut fence = None;
        for line in clean.trim_end().lines() {
            let trimmed = line.trim_start_matches(' ');
            let marker = trimmed.chars().next();
            let width = trimmed.chars().take_while(|c| Some(*c) == marker).count();
            let fenced = line.len() - trimmed.len() <= 3
                && matches!(marker, Some('\x60' | '~'))
                && width >= 3;
            if let Some((opening, length)) = fence {
                if fenced
                    && marker == opening
                    && width >= length
                    && trimmed[width..].trim().is_empty()
                {
                    fence = None;
                }
                output.push(line.to_owned());
            } else if fenced && !(marker == Some('\x60') && trimmed[width..].contains('\x60')) {
                fence = Some((marker, width));
                output.push(line.to_owned());
            } else {
                // 正文中的链接和嵌入资源由来源表与交付记录生成。代码块保留脱敏后的原字节。
                output.push(
                    line.replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                        .replace("](", "&#93;(")
                        .replace("]:", "&#93;:"),
                );
            }
        }
        // 单段回复中的未闭合栅栏不能吞掉后续成员、来源或交付清单。
        if let Some((Some(marker), width)) = fence {
            output.push(marker.to_string().repeat(width));
        }
        output.join("\n")
    }

    pub fn file(&self, input: &str, linked: bool) -> Option<String> {
        let path = input.replace('\\', "/");
        if path.split('/').any(|p| {
            p.is_empty()
                || matches!(p, "." | "..")
                || p.contains(':')
                || p.chars().any(char::is_control)
        }) || self.clean(&path) != path
        {
            return None;
        }
        if !linked {
            return Some(literal(&path));
        }
        let mut url = Url::parse("https://example.invalid/").ok()?;
        url.path_segments_mut().ok()?.extend(path.split('/'));
        Some(format!(
            "[{}](<.{}>)",
            literal(&path),
            url.path().replace('<', "%3C").replace('>', "%3E")
        ))
    }
}
