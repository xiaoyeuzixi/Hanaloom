use crate::{AppError, SearchProvider, Store, WebSource, storage::storage_error};
use std::fmt::Write;
use url::Url;

// 网页标题、片段、检索词与成员名称都作为文字写入 Markdown。
pub(crate) fn literal(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\\' | '[' | ']' | '*' | '_' | '~' | '|' | '#' | '!' | '`' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn markdown_url(raw: &str) -> Result<String, AppError> {
    let invalid = || AppError::new("evidence_url", "保存的网页来源地址无效。");
    let url = Url::parse(raw).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    Ok(url
        .as_str()
        .replace('&', "&amp;")
        .replace('<', "%3C")
        .replace('>', "%3E"))
}

impl Store {
    /// 导出本次检索及此发言实际引用的共享资料。读取整次发言，独立于界面翻页。
    pub fn evidence_markdown(&self, run_id: &str) -> Result<String, AppError> {
        self.evidence_markdown_with_pages(run_id, true)
    }

    pub(crate) fn evidence_markdown_with_pages(
        &self,
        run_id: &str,
        pages: bool,
    ) -> Result<String, AppError> {
        let run = self
            .chat_run(run_id)?
            .ok_or_else(|| AppError::new("run_missing", "找不到这次发言。"))?;
        let mut sql = self.connection.prepare_cached(
            "SELECT source, provider, strftime('%Y-%m-%d %H:%M:%S UTC', fetched_at,'unixepoch'), partial, cited
             FROM web_run_references WHERE run_id=?1 AND (own OR cited)
             ORDER BY own DESC, fetched_at, origin, position",
        )?;
        let mut rows = sql.query([run_id])?;
        let mut document = format!("# 网页来源\n\n成员 · {}\n\n", literal(&run.member.name));
        if let Some(search) = run.research {
            writeln!(
                document,
                "检索词 · {}\n",
                literal(&search.queries.join(" · "))
            )
            .unwrap();
        }
        let mut found = false;
        while let Some(row) = rows.next()? {
            let data: String = row.get(0)?;
            let source: WebSource = serde_json::from_str(&data).map_err(storage_error)?;
            let provider: String = row.get(1)?;
            let provider: SearchProvider =
                serde_json::from_value(provider.into()).map_err(storage_error)?;
            let label = match provider {
                SearchProvider::Mwmbl => "Mwmbl",
                SearchProvider::Searxng => "SearXNG",
                SearchProvider::Deepseek => "DeepSeek Search",
            };
            let fetched: String = row.get(2)?;
            let partial: bool = row.get(3)?;
            let cited: bool = row.get(4)?;
            writeln!(
                document,
                "## [{}](<{}>)\n",
                literal(&source.title),
                markdown_url(&source.url)?
            )
            .unwrap();
            write!(document, "{} · {label} · {fetched}", literal(&source.id)).unwrap();
            if cited {
                document.push_str(" · 本轮引用");
            }
            if partial {
                document.push_str(" · 部分引擎未响应");
            }
            document.push_str("\n\n");
            if !source.snippet.is_empty() {
                writeln!(document, "> 检索片段 · {}\n", literal(&source.snippet)).unwrap();
            }
            found = true;
        }
        if pages {
            let mut query = self.connection.prepare_cached(
                "SELECT DISTINCT ref,source->>'$.title',final_url,body,strftime('%Y-%m-%d %H:%M:%S UTC',fetched_at,'unixepoch'),source_id,paragraph
                 FROM web_cited_paragraphs WHERE run_id=?1 ORDER BY source_id,paragraph"
            )?;
            let mut rows = query.query([run_id])?;
            while let Some(row) = rows.next()? {
                let field = |i| row.get::<_, String>(i).map_err(storage_error);
                writeln!(
                    document,
                    "## [{}](<{}>) · {}\n\n网页正文 · {} · 本轮引用\n\n> {}\n",
                    literal(&field(1)?),
                    markdown_url(&field(2)?)?,
                    field(0)?,
                    field(4)?,
                    literal(&field(3)?)
                )
                .unwrap();
                found = true;
            }
        }
        if !found {
            return Err(AppError::new(
                "evidence_empty",
                "这次发言没有可导出的网页来源。",
            ));
        }
        document.pop();
        Ok(document)
    }
}
