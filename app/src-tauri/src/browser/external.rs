use super::{BrowserControl, control::LeaseGuard, error, runtime};
use hanaloom_core::{AppError, browser::BrowserKind};
use serde_json::Value;
use std::{
    path::Path,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::Manager;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
};

struct Command {
    payload: Value,
    guard: LeaseGuard,
    reply: oneshot::Sender<Result<Value, AppError>>,
}

#[derive(Clone)]
pub(super) struct ExternalPage {
    pub target: BrowserKind,
    pub id: String,
    pub title: Option<String>,
    pub attached: bool,
    alive: Arc<AtomicBool>,
    tx: mpsc::Sender<Command>,
    stop: tokio::sync::watch::Sender<bool>,
}

fn disconnected() -> AppError {
    error("目标标签页已断开，请关闭此连接并重新打开。")
}

impl ExternalPage {
    pub async fn start(
        data: &Path,
        target: BrowserKind,
        app: tauri::AppHandle,
        session: String,
        attached: bool,
    ) -> Result<Self, AppError> {
        let channel = match target {
            BrowserKind::Edge => "msedge",
            BrowserKind::Chrome => "chrome",
            BrowserKind::Builtin => return Err(error("请选择外部浏览器。")),
        };
        let (node, package) = runtime::prepare(data).await?;
        let mut child = runtime::node(&node)
            .arg("-e")
            .arg(concat!(
                include_str!("page-action.js"),
                "\n",
                include_str!("external-page.cjs")
            ))
            .arg(package)
            .arg(channel)
            .arg(if attached { "existing" } else { "new" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| error("无法启动浏览器连接组件。"))?;
        let mut input = child.stdin.take().ok_or_else(disconnected)?;
        let mut output = BufReader::new(child.stdout.take().ok_or_else(disconnected)?).lines();
        let (tx, mut rx) = mpsc::channel::<Command>(12);
        let (stop, mut stopped) = tokio::sync::watch::channel(false);
        let alive = Arc::new(AtomicBool::new(true));
        let connected = alive.clone();
        let id = uuid::Uuid::new_v4().to_string();
        let watch_id = id.clone();
        // 由一个长驻任务读写管道。取消中的调用仍消费其回执，下一次调用不会收到旧响应。
        tauri::async_runtime::spawn(async move {
            loop {
                let cmd = tokio::select! {
                    biased;
                    _ = stopped.changed() => break,
                    cmd = rx.recv() => match cmd {Some(cmd) => cmd, None => break},
                    _ = output.next_line() => break,
                };
                if cmd.reply.is_closed() {
                    continue;
                }
                if let Err(e) = (cmd.guard)() {
                    let _ = cmd.reply.send(Err(e));
                    continue;
                }
                let mut bytes = cmd.payload.to_string().into_bytes();
                bytes.push(b'\n');
                let budget = if cmd.payload["op"] == "attach" {
                    60
                } else {
                    22
                };
                let line = tokio::time::timeout(Duration::from_secs(budget), async {
                    input.write_all(&bytes).await.ok()?;
                    let line = output.next_line().await.ok()??;
                    serde_json::from_str::<Value>(&line).ok()
                });
                let line = tokio::select! {
                    biased;
                    _ = stopped.changed() => break,
                    line = line => match line {
                        Ok(message) => message,
                        Err(_) => {
                            let reason = if cmd.payload["op"] == "attach" {
                                "未收到浏览器授权。请重试并在扩展里确认一个标签页。"
                            } else {
                                "浏览器操作超时，请检查目标后重试。"
                            };
                            let _ = cmd.reply.send(Err(error(reason)));
                            break;
                        }
                    },
                };
                let Some(message) = line.filter(|m| m["closed"] != true) else {
                    let _ = cmd.reply.send(Err(disconnected()));
                    break;
                };
                let result = match message.get("result") {
                    Some(value) => Ok(value.clone()),
                    None => Err(match message["error"].as_str() {
                        Some("launch") => {
                            error("无法打开指定品牌的任务窗口，请检查该浏览器是否已安装。")
                        }
                        Some("address") => error("目标当前不是可操作的 HTTP 或 HTTPS 网页。"),
                        Some("extension") => {
                            error("当前浏览器没有启用 Playwright 扩展。请安装后重试。")
                        }
                        Some("attach") => error("浏览器连接未获允许，请重试并在扩展里确认。"),
                        Some("choose") => error("请在扩展里只选择一个已经打开的网页标签。"),
                        Some("closed") => disconnected(),
                        _ => error("网页未完成这次操作，请检查目标及网络后重试。"),
                    }),
                };
                let _ = cmd.reply.send(result);
            }
            // 主动停止已通知界面，进程退出只报告尚未通知的意外断开。
            if connected.swap(false, Ordering::AcqRel)
                && let Some(control) = app.try_state::<BrowserControl>()
            {
                control.external_closed(&session, &watch_id);
            }
            drop(input);
            if tokio::time::timeout(Duration::from_secs(4), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
            }
        });
        Ok(Self {
            target,
            id,
            title: None,
            attached,
            alive,
            tx,
            stop,
        })
    }
    pub fn connected(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
    pub fn disconnect(&self) -> bool {
        let was_connected = self.alive.swap(false, Ordering::AcqRel);
        let _ = self.stop.send(true);
        was_connected
    }
    pub async fn request(&self, payload: Value, guard: LeaseGuard) -> Result<Value, AppError> {
        if !self.connected() {
            return Err(disconnected());
        }
        let (reply, receive) = oneshot::channel();
        self.tx
            .send(Command {
                payload,
                guard,
                reply,
            })
            .await
            .map_err(|_| disconnected())?;
        receive.await.map_err(|_| disconnected())?
    }
}
