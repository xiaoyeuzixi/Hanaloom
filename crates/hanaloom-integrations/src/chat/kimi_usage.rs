use super::meter::Meter;
use hanaloom_core::{AppError, TokenReport};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// Kimi 的 print 输出只有消息。运行结束后读取本次临时配置中的主成员步骤记录。
pub(super) fn collect(profile: &Path, meter: &Meter) -> Result<(), AppError> {
    let Ok(root) = profile.canonicalize() else {
        return Ok(());
    };
    let sessions = root.join("sessions");
    for workspace in children(&sessions, &root) {
        for session in children(&workspace, &root) {
            let path = session.join("agents/main/wire.jsonl");
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            if !path.starts_with(&session) {
                continue;
            }
            let Ok(file) = fs::File::open(path) else {
                continue;
            };
            const LIMIT: u64 = 8 * 1024 * 1024;
            // 异常日志不阻塞对话，也不从部分 JSON 行推算缺失用量。
            let mut bytes = Vec::new();
            if file.take(LIMIT + 1).read_to_end(&mut bytes).is_err() {
                continue;
            }
            for line in bytes.split_inclusive(|b| *b == b'\n') {
                if line.last() != Some(&b'\n') {
                    break;
                }
                let Ok(record) = serde_json::from_slice::<Value>(line) else {
                    continue;
                };
                let event = &record["event"];
                if event["type"] != "step.end" {
                    continue;
                }
                if let (Some(id), Some(usage)) = (event["uuid"].as_str(), event.get("usage")) {
                    let count = |k: &str| super::meter::count(&usage[k]);
                    let cached = count("inputCacheRead");
                    // Kimi 将未报告的缓存保留为未知，只有三项齐备才给出完整输入。
                    let input = count("inputOther")
                        .zip(cached)
                        .zip(count("inputCacheCreation"))
                        .and_then(|((other, read), creation)| {
                            other.checked_add(read)?.checked_add(creation)
                        });
                    meter.report(
                        id,
                        TokenReport {
                            input,
                            cached,
                            output: count("output"),
                            total: None,
                        },
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn children(parent: &Path, root: &Path) -> Vec<PathBuf> {
    let Ok(parent) = parent.canonicalize() else {
        return Vec::new();
    };
    if !parent.starts_with(root) {
        return Vec::new();
    }
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.path().canonicalize().ok())
        .filter(|path| path.starts_with(root))
        .take(32)
        .collect()
}
