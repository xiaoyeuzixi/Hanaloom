use super::{error, runtime};
use hanaloom_core::{
    AppError,
    browser::{AssignedPage, BrowserKind, TaskBrowserTarget},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex as AsyncMutex, mpsc, oneshot, watch},
};
use uuid::Uuid;

#[derive(Clone)]
struct BrowserWorker(mpsc::UnboundedSender<Command>);

type Reply = oneshot::Sender<Result<Value, AppError>>;
type Cooldowns = Arc<Mutex<HashMap<String, SiteCooldown>>>;

#[derive(Deserialize, Serialize)]
struct SiteCooldown {
    origin: String,
    status: u16,
    until: u64,
}

fn unix_millis() -> u64 {
    SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

struct Command {
    payload: Value,
    pending: Option<(watch::Receiver<bool>, Reply)>,
}

fn stopped() -> AppError {
    error("此成员的采集网页已停止。")
}

impl BrowserWorker {
    async fn start(data: &Path, cooldowns: Cooldowns) -> Result<Self, AppError> {
        let (node, package) = runtime::prepare(data).await?;
        // 采集进程空闲退出时，应用仍记住站点要求的等待时间。
        let initial = {
            let now = unix_millis();
            let mut limits = cooldowns.lock().map_err(|_| stopped())?;
            limits.retain(|_, site| site.until.saturating_add(10_000) > now);
            json!({"op":"restore","limits":limits.values().collect::<Vec<_>>()})
        };
        let mut child = runtime::node(&node)
            .arg("-e")
            .arg(concat!(
                include_str!("page-action.js"),
                "\n",
                include_str!("task-rate.cjs"),
                "\n",
                include_str!("task-page.cjs")
            ))
            .arg(package)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| error("无法启动网页采集组件。"))?;
        let mut input = child.stdin.take().ok_or_else(stopped)?;
        let mut lines = BufReader::new(child.stdout.take().ok_or_else(stopped)?).lines();
        tokio::time::timeout(
            Duration::from_secs(2),
            input.write_all(format!("{initial}\n").as_bytes()),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(stopped)?;
        let (tx, mut commands) = mpsc::unbounded_channel::<Command>();
        tauri::async_runtime::spawn(async move {
            let mut replies = HashMap::<Uuid, (String, Reply)>::new();
            let mut pages = HashSet::new();
            // 同一个管道可以同时等待多张网页的回执。用请求号对齐结果，别的页面无需等待。
            loop {
                tokio::select! {
                    biased;
                    command = commands.recv() => {
                        let Some(Command {mut payload, pending}) = command else { break };
                        let target = payload["target"].as_str().unwrap_or_default().to_owned();
                        if let Some((active, reply)) = pending {
                            if *active.borrow() || reply.is_closed() {
                                continue;
                            }
                            if payload["op"] == "open" {
                                pages.insert(target.clone());
                            }
                            let id = Uuid::new_v4();
                            payload["request"] = json!(id);
                            replies.insert(id, (target, reply));
                        } else {
                            pages.remove(&target);
                            replies.retain(|_, (owner, _)| owner != &target);
                        }
                        let mut bytes = serde_json::to_vec(&payload).unwrap_or_default();
                        bytes.push(b'\n');
                        if !matches!(tokio::time::timeout(Duration::from_secs(2), input.write_all(&bytes)).await, Ok(Ok(()))) {
                            break;
                        }
                    }
                    line = lines.next_line() => {
                        let Ok(Some(line)) = line else { break };
                        let Ok(response) = serde_json::from_str::<Value>(&line) else { break };
                        if let Some(feedback) = response.get("cooldown") {
                            if let Ok(site) = SiteCooldown::deserialize(feedback)
                                && let Ok(mut limits) = cooldowns.lock()
                            {
                                let now = unix_millis();
                                limits.retain(|_, entry| entry.until.saturating_add(10_000) > now);
                                limits.insert(site.origin.clone(), site);
                            }
                            continue;
                        }
                        let Some(id) = response["request"].as_str().and_then(|s| Uuid::parse_str(s).ok()) else { break };
                        if let Some((_, reply)) = replies.remove(&id) {
                            let _ = reply.send(worker_result(response));
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(20)), if pages.is_empty() => break,
                }
            }
            commands.close();
            drop(commands);
            drop(replies);
            drop(input);
            if tokio::time::timeout(Duration::from_secs(4), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
            }
        });
        Ok(Self(tx))
    }
}

fn worker_result(response: Value) -> Result<Value, AppError> {
    if let Some(result) = response.get("result") {
        return Ok(result.clone());
    }
    Err(match response["error"].as_str() {
        Some("address") => error("采集网页已离开本任务指定的站点。"),
        Some("rate") => {
            let status = response["status"].as_u64().unwrap_or(429);
            let retry_at_ms = response["retryAt"].as_u64();
            let wait = retry_at_ms.map_or(0, hanaloom_core::browser::retry_seconds);
            let message = if wait > 0 {
                format!("站点返回 HTTP {status}，网页请求未完成。请在约 {wait} 秒后重试此分工。")
            } else {
                format!("站点返回 HTTP {status}，网页请求在本次等待时间内未完成。请重试此分工。")
            };
            let mut error = AppError::new("browser_rate_limited", &message);
            error.retry_at_ms = retry_at_ms;
            error
        }
        Some("http") => {
            let status = response["status"]
                .as_u64()
                .filter(|status| (400..=599).contains(status));
            status.map_or_else(
                || error("采集网页未能打开，站点返回了错误响应。"),
                |status| error(&format!("采集网页未能打开，站点返回 HTTP {status}。")),
            )
        }
        Some("navigation") => error("采集网页未能打开。请核对地址、站点响应和页面是否发生跳转。"),
        Some("launch") => error("无法启动指定浏览器，请检查本机的 Edge 或 Chrome 安装。"),
        Some("stopped") => stopped(),
        _ => error("网页操作未完成，请查看本次分工后重试。"),
    })
}

#[derive(Clone)]
pub(super) struct TaskPage {
    session: String,
    context_id: uuid::Uuid,
    worker: BrowserWorker,
    stop: watch::Sender<bool>,
    pub target: TaskBrowserTarget,
    pub interact: bool,
}

impl TaskPage {
    pub async fn call(&self, mut payload: Value, seconds: u64) -> Result<Value, AppError> {
        let mut stopped_signal = self.stop.subscribe();
        if *stopped_signal.borrow() {
            return Err(stopped());
        }
        payload["target"] = json!(self.context_id);
        let (reply, response) = oneshot::channel();
        self.worker
            .0
            .send(Command {
                payload,
                pending: Some((stopped_signal.clone(), reply)),
            })
            .map_err(|_| stopped())?;
        tokio::select! {
            biased;
            _ = stopped_signal.changed() => Err(stopped()),
            result = tokio::time::timeout(Duration::from_secs(seconds), response) => result
                .map_err(|_| error("采集网页响应超时，请重试此分工。"))?
                .map_err(|_| stopped())?,
        }
    }

    fn close(self) {
        self.stop.send_replace(true);
        let _ = self.worker.0.send(Command {
            payload: json!({"op":"close","target":self.context_id}),
            pending: None,
        });
    }
}

#[derive(Default)]
pub(super) struct TaskPages {
    worker: AsyncMutex<Option<BrowserWorker>>,
    cooldowns: Cooldowns,
    active: Mutex<HashMap<String, TaskPage>>,
}

impl TaskPages {
    pub async fn prepare(
        &self,
        data: &Path,
        session: &str,
        run: &hanaloom_core::ChatRun,
        page: &AssignedPage,
    ) -> Result<TaskPage, AppError> {
        if page.kind == BrowserKind::Builtin {
            return Err(error("请选择 Edge 或 Chrome 采集网页。"));
        }
        let mut current = self.worker.lock().await;
        if current.as_ref().is_none_or(|worker| worker.0.is_closed()) {
            *current = Some(BrowserWorker::start(data, self.cooldowns.clone()).await?);
        }
        let worker = current.as_ref().expect("采集浏览器已准备").clone();
        let (stop, _) = watch::channel(false);
        Ok(TaskPage {
            session: session.to_owned(),
            context_id: uuid::Uuid::new_v4(),
            worker,
            stop,
            target: TaskBrowserTarget {
                run_id: run.id.clone(),
                number: page.number,
                member: run.member.name.clone(),
                kind: page.kind,
                url: page.url.clone(),
                title: String::new(),
                connecting: true,
            },
            interact: page.interact,
        })
    }

    pub fn register(&self, page: TaskPage) -> Result<(), AppError> {
        let mut active = self.active.lock().map_err(|_| stopped())?;
        let id = page.target.run_id.clone();
        if active.contains_key(&id) {
            return Err(error("此分工已经绑定采集网页。"));
        }
        active.insert(id, page);
        Ok(())
    }

    pub fn ready(&self, run: &str, title: &str) -> Result<(), AppError> {
        let mut active = self.active.lock().map_err(|_| stopped())?;
        let page = active.get_mut(run).ok_or_else(stopped)?;
        page.target.title = title.to_owned();
        page.target.connecting = false;
        Ok(())
    }

    pub fn get(&self, session: &str, run: &str) -> Result<TaskPage, AppError> {
        self.active
            .lock()
            .map_err(|_| stopped())?
            .get(run)
            .filter(|page| page.session == session)
            .cloned()
            .ok_or_else(stopped)
    }

    pub fn remove(&self, session: &str, run: &str) -> bool {
        let Ok(mut active) = self.active.lock() else {
            return false;
        };
        if !active.get(run).is_some_and(|page| page.session == session) {
            return false;
        }
        let removed = active.remove(run);
        drop(active);
        if let Some(page) = removed {
            page.close();
        }
        true
    }

    pub fn clear(&self, matches: impl Fn(&str) -> bool) -> Vec<String> {
        let Ok(mut active) = self.active.lock() else {
            return Vec::new();
        };
        let removed = active
            .extract_if(|_, page| matches(&page.session))
            .map(|(_, page)| page)
            .collect::<Vec<_>>();
        drop(active);
        let mut sessions = HashSet::new();
        for page in removed {
            sessions.insert(page.session.clone());
            page.close();
        }
        sessions.into_iter().collect()
    }

    pub fn targets(&self, session: &str) -> Vec<TaskBrowserTarget> {
        let Ok(active) = self.active.lock() else {
            return Vec::new();
        };
        let mut targets: Vec<_> = active
            .values()
            .filter(|page| page.session == session && !page.worker.0.is_closed())
            .map(|page| page.target.clone())
            .collect();
        targets.sort_unstable_by(|a, b| a.member.cmp(&b.member).then(a.run_id.cmp(&b.run_id)));
        targets
    }
}
