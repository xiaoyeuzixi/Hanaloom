use dom_query::Document;
use encoding_rs::{Encoding, UTF_8};
use hanaloom_core::{AppError, WebPage};
use reqwest::{Client, Url, header, redirect::Policy};
use sha2::{Digest, Sha256};
use std::{net::IpAddr, time::Duration};

const MAX_BYTES: usize = 2 * 1024 * 1024;

fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || a == 0
                || a >= 224
                || a == 100 && (64..128).contains(&b)
                || a == 198 && (18..=19).contains(&b)
                || a == 192 && ((b == 0 && c == 0) || (b == 88 && c == 99)))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            // 仅接受全球单播地址，并排除过渡隧道、协议保留段和文档地址。
            (a & 0xe000) == 0x2000
                && a != 0x2002
                && !(a == 0x2001 && (b <= 0x1ff || b == 0xdb8))
                && !(a == 0x3fff && b <= 0xfff)
        }
    }
}

fn forbidden() -> AppError {
    AppError::new("page_address", "正文阅读仅支持公开网页地址。")
}
fn network() -> AppError {
    AppError::new("page_network", "未能连接网页，请检查网络后重试。")
}

pub async fn fetch_page(raw: &str) -> Result<WebPage, AppError> {
    tokio::time::timeout(Duration::from_secs(12), fetch(raw))
        .await
        .map_err(|_| AppError::new("page_timeout", "网页读取超时，请重试。"))?
}

async fn fetch(raw: &str) -> Result<WebPage, AppError> {
    let mut url = Url::parse(raw).map_err(|_| forbidden())?;
    for _ in 0..=4 {
        if !matches!(url.scheme(), "https" | "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.as_str().len() > 4096
        {
            return Err(forbidden());
        }
        url.set_fragment(None);
        let host = url
            .host_str()
            .ok_or_else(forbidden)?
            .trim_start_matches('[')
            .trim_end_matches(']');
        let port = url.port_or_known_default().ok_or_else(forbidden)?;
        let addrs: Vec<_> = tokio::net::lookup_host((host, port))
            .await
            .map_err(|_| network())?
            .collect();
        if addrs.is_empty() || addrs.iter().any(|a| !public_address(a.ip())) {
            return Err(forbidden());
        }
        // 每次跳转单独解析、验证并固定连接地址。客户端不继承代理、Cookie 或模型服务的认证头。
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .resolve_to_addrs(host, &addrs)
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| network())?;
        let mut response = client
            .get(url.clone())
            .header(
                header::ACCEPT,
                "text/html, text/plain, application/xhtml+xml",
            )
            .send()
            .await
            .map_err(|_| network())?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|s| s.to_str().ok())
                .ok_or_else(forbidden)?;
            url = url.join(location).map_err(|_| forbidden())?;
            continue;
        }
        if !response.status().is_success() {
            return Err(AppError::new(
                "page_http",
                &format!("网页返回 HTTP {}。", response.status().as_u16()),
            ));
        }
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|s| s.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut fields = content_type.split(';').map(str::trim);
        let kind = fields.next().unwrap_or("");
        if !matches!(kind, "text/plain" | "text/html" | "application/xhtml+xml") {
            return Err(AppError::new("page_type", "当前支持 HTML 和纯文本网页。"));
        }
        let too_large = || AppError::new("page_size", "网页超过 2 MiB 读取上限。");
        if response
            .content_length()
            .is_some_and(|n| n > MAX_BYTES as u64)
        {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| network())? {
            if chunk.len() > MAX_BYTES - bytes.len() {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        let charset = fields
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| k.trim() == "charset")
            .and_then(|(_, v)| Encoding::for_label(v.trim().trim_matches('"').as_bytes()));
        let (encoding, start) = Encoding::for_bom(&bytes).unwrap_or((charset.unwrap_or(UTF_8), 0));
        let (text, _) = encoding.decode_without_bom_handling(&bytes[start..]);
        let (paragraphs, truncated) = paragraphs(&text, kind != "text/plain")?;
        let digest = Sha256::digest(paragraphs.join("\n\n").as_bytes());
        let mut sha256 = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write;
            write!(sha256, "{byte:02x}").expect("字符串可写入摘要");
        }
        return Ok(WebPage {
            final_url: url.into(),
            fetched_at: super::now(),
            sha256,
            truncated,
            paragraphs,
        });
    }
    Err(AppError::new("page_redirect", "网页跳转次数过多。"))
}

fn paragraphs(text: &str, html: bool) -> Result<(Vec<String>, bool), AppError> {
    let article;
    let text = if html {
        let doc = Document::from(text);
        doc.select("script,style,noscript,template,nav,footer,aside,form,iframe,svg,canvas,[hidden],[aria-hidden=true],[role=navigation],[role=menu],.menu,.sidebar,.rightsidebar,.searchmenu").remove();
        let main = doc.select_single("main, [role=main], article");
        article = if main.is_empty() {
            doc.select("header, [role=banner]").remove();
            doc.select_single("body").formatted_text()
        } else {
            main.formatted_text()
        };
        article.as_ref()
    } else {
        text
    };
    let mut result = Vec::new();
    let mut total = 0;
    for line in text.lines() {
        let normalized = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut chars = normalized.chars().peekable();
        while chars.peek().is_some() {
            if result.len() >= 160 || total >= 48_000 {
                return Ok((result, true));
            }
            let part: String = chars.by_ref().take((48_000 - total).min(2000)).collect();
            total += part.chars().count();
            result.push(part);
        }
    }
    if result.is_empty() {
        return Err(AppError::new("page_empty", "该网页没有可读取的静态正文。"));
    }
    Ok((result, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn article_preserves_order_and_text_bounds() {
        let html = "<nav>目录</nav><main><h1>题目</h1><p>一 <b>二</b></p><p hidden>隐藏</p><p>三</p><script>跳过</script></main><footer>网站</footer>";
        assert_eq!(
            paragraphs(html, true).unwrap(),
            (vec!["题目".into(), "一 二".into(), "三".into()], false)
        );
        let (parts, short) = paragraphs(&"测".repeat(48_001), false).unwrap();
        assert!(short);
        assert_eq!(parts.concat().chars().count(), 48_000);
        assert!(paragraphs(" \n ", false).is_err());
    }
    #[test]
    fn connections_require_public_unicast() {
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.1.1",
            "100.64.1.1",
            "198.18.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fe80::1",
            "2002::1",
            "2001:db8::1",
        ] {
            assert!(!public_address(address.parse().unwrap()));
        }
        assert!(public_address("1.1.1.1".parse().unwrap()));
        assert!(public_address("2606:4700:4700::1111".parse().unwrap()));
    }
}
