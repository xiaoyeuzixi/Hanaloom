use hanaloom_core::ChatStatus;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const SEGMENT_BYTES: u64 = 64 * 1024;
const SEGMENTS: usize = 4;
const EXPORT_LIMIT: usize = 200;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FailureCategory {
    Quota,
    RateLimit,
    Timeout,
    Connection,
    Protocol,
    Process,
    Settlement,
    Other,
}

impl FailureCategory {
    fn from_code(code: &str) -> Self {
        match code {
            "account_empty" | "http_402" => Self::Quota,
            "browser_rate_limited" | "http_429" => Self::RateLimit,
            "run_timeout" | "network_timeout" => Self::Timeout,
            "network" | "network_connect" | "http_502" | "http_503" | "http_504" => {
                Self::Connection
            }
            "cli_protocol" | "invalid_response" | "tool_request" => Self::Protocol,
            "spawn_failed" | "agent_exit" | "process_wait" | "stdin_failed" | "worker" => {
                Self::Process
            }
            _ => Self::Other,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum DiagnosticEvent {
    ApplicationStarted,
    StorageUnavailable,
    AgentFinished {
        runtime: Option<String>,
        status: ChatStatus,
        category: Option<FailureCategory>,
    },
    CacheCleaned {
        removed: u32,
        errors: u32,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiagnosticRecord {
    timestamp: u64,
    event: DiagnosticEvent,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    format_version: u32,
    application_version: String,
    platform: &'static str,
    architecture: &'static str,
    write_failures: usize,
    unreadable_segments: usize,
    skipped_records: usize,
    events: Vec<DiagnosticRecord>,
}

pub struct Diagnostics {
    root: PathBuf,
    gate: Mutex<()>,
    write_failures: AtomicUsize,
}

impl Diagnostics {
    pub fn new(data: &Path) -> Self {
        Self {
            root: data.join("diagnostics"),
            gate: Mutex::new(()),
            write_failures: AtomicUsize::new(0),
        }
    }

    pub fn agent_finished(&self, runtime: &str, status: ChatStatus, code: Option<&str>) {
        let category = (status == ChatStatus::Failed).then(|| {
            code.map(FailureCategory::from_code)
                .unwrap_or(FailureCategory::Settlement)
        });
        self.record(DiagnosticEvent::AgentFinished {
            runtime: crate::catalog::known_runtime(runtime).map(str::to_owned),
            status,
            category,
        });
    }

    pub fn record(&self, event: DiagnosticEvent) {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if self.append(&DiagnosticRecord { timestamp, event }).is_err() {
            // 诊断写入独立于会话提交，磁盘错误只计入诊断报告。
            self.write_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn segment(&self, index: usize) -> PathBuf {
        self.root.join(format!("runtime-{index}.jsonl"))
    }

    fn read_segment(&self, index: usize) -> io::Result<Vec<u8>> {
        let path = self.segment(index);
        let mut bytes = Vec::new();
        if metadata(&path, false)?.is_some() {
            File::open(path)?
                .take(SEGMENT_BYTES)
                .read_to_end(&mut bytes)?;
        }
        Ok(bytes)
    }

    fn lock(&self) -> io::Result<std::sync::MutexGuard<'_, ()>> {
        self.gate
            .lock()
            .map_err(|_| io::Error::other("诊断目录暂不可用"))
    }

    fn append(&self, entry: &DiagnosticRecord) -> io::Result<()> {
        let _guard = self.lock()?;
        if metadata(&self.root, true)?.is_none() {
            fs::create_dir(&self.root)?;
        }
        let path = self.segment(0);
        let len = metadata(&path, false)?.map_or(0, |m| m.len());
        // 先写分隔符，断电留下的半行不会连到下一条完整记录。
        let mut bytes = vec![b'\n'];
        serde_json::to_writer(&mut bytes, entry)?;
        if len.saturating_add(bytes.len() as u64) > SEGMENT_BYTES {
            self.rotate()?;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(&bytes)
    }

    fn rotate(&self) -> io::Result<()> {
        // 先核对四个固定文件，再逆序移动，避免打开或改写目录链接。
        for index in 0..SEGMENTS {
            metadata(&self.segment(index), false)?;
        }
        let last = self.segment(SEGMENTS - 1);
        if last.is_file() {
            fs::remove_file(&last)?;
        }
        for index in (1..SEGMENTS).rev() {
            let current = self.segment(index - 1);
            if current.is_file() {
                fs::rename(current, self.segment(index))?;
            }
        }
        Ok(())
    }

    pub fn report(&self, application_version: String) -> io::Result<DiagnosticReport> {
        let _guard = self.lock()?;
        let mut events = VecDeque::with_capacity(EXPORT_LIMIT);
        let mut unreadable_segments = 0;
        let mut skipped_records = 0;
        if metadata(&self.root, true)?.is_some() {
            for index in (0..SEGMENTS).rev() {
                // 单段被系统占用时，仍可导出其余日志，并单独注明缺失的分段。
                let Ok(bytes) = self.read_segment(index) else {
                    unreadable_segments += 1;
                    continue;
                };
                for line in bytes
                    .split(|byte| *byte == b'\n')
                    .filter(|line| !line.is_empty())
                {
                    let Ok(mut record) = serde_json::from_slice::<DiagnosticRecord>(line) else {
                        skipped_records += 1;
                        continue;
                    };
                    if let DiagnosticEvent::AgentFinished { runtime, .. } = &mut record.event {
                        *runtime = runtime
                            .as_deref()
                            .and_then(crate::catalog::known_runtime)
                            .map(str::to_owned);
                    }
                    if events.len() == EXPORT_LIMIT {
                        events.pop_front();
                    }
                    events.push_back(record);
                }
            }
        }
        Ok(DiagnosticReport {
            format_version: 1,
            application_version,
            platform: std::env::consts::OS,
            architecture: std::env::consts::ARCH,
            write_failures: self.write_failures.load(Ordering::Relaxed),
            unreadable_segments,
            skipped_records,
            events: events.into(),
        })
    }
}

fn metadata(path: &Path, directory: bool) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(info) => {
            #[cfg(windows)]
            let linked = {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            };
            #[cfg(not(windows))]
            let linked = info.is_symlink();
            if linked
                || if directory {
                    !info.is_dir()
                } else {
                    !info.is_file()
                }
            {
                return Err(io::Error::other("诊断存储位置无效"));
            }
            Ok(Some(info))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn rotation_keeps_recent_typed_records_inside_the_log_directory() {
        let temp = tempfile::tempdir().unwrap();
        let log = Diagnostics::new(temp.path());
        let outside = temp.path().join("待接收交付.md");
        fs::write(&outside, "交付校验").unwrap();
        log.record(DiagnosticEvent::ApplicationStarted);
        let old = json!({
            "timestamp": 1,
            "event": {"type": "cacheCleaned", "removed": 42, "errors": 0}
        });
        for index in 1..SEGMENTS {
            fs::write(log.segment(index), format!("{old}\n")).unwrap();
        }
        let legacy = json!({
            "timestamp": 2,
            "event": {"type": "agentFinished", "runtime": "不在清单的输入", "status": "failed"}
        });
        let incomplete = b"unfinished-record";
        let mut current = format!("{legacy}\n").into_bytes();
        current.resize(SEGMENT_BYTES as usize - incomplete.len(), b' ');
        current.extend(incomplete);
        fs::write(log.segment(0), &current).unwrap();

        log.agent_finished("geminiCli", ChatStatus::Failed, Some("account_empty"));
        let report = serde_json::to_value(log.report("验收版本".into()).unwrap()).unwrap();
        let events = report["events"].as_array().unwrap();
        assert_eq!(report["skippedRecords"], 1);
        assert_eq!(report["writeFailures"], 0);
        assert_eq!(report["unreadableSegments"], 0);
        assert_eq!(events.len(), 4);
        assert_eq!(events[2]["event"]["runtime"], Value::Null);
        assert_eq!(events[3]["event"]["category"], "quota");
        assert_eq!(events[3]["event"]["runtime"], "geminiCli");
        assert_eq!(fs::read(log.segment(1)).unwrap(), current);
        assert_eq!(fs::read_to_string(outside).unwrap(), "交付校验");
        assert!(!report.to_string().contains("不在清单的输入"));
        assert!(
            (0..SEGMENTS).all(|i| fs::metadata(log.segment(i)).unwrap().len() <= SEGMENT_BYTES)
        );
    }

    #[cfg(windows)]
    #[test]
    fn export_keeps_readable_segments_during_a_windows_sharing_lock() {
        use std::os::windows::fs::OpenOptionsExt;

        let temp = tempfile::tempdir().unwrap();
        let log = Diagnostics::new(temp.path());
        log.record(DiagnosticEvent::ApplicationStarted);
        let archived = log.segment(1);
        fs::copy(log.segment(0), &archived).unwrap();
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&archived)
            .unwrap();
        let partial = log.report("验收版本".into()).unwrap();
        assert_eq!(partial.unreadable_segments, 1);
        assert_eq!(partial.events.len(), 1);
        assert_eq!(partial.skipped_records, 0);

        drop(lock);
        let complete = log.report("验收版本".into()).unwrap();
        assert_eq!(complete.unreadable_segments, 0);
        assert_eq!(complete.events.len(), 2);
    }
}
