//! 语音包与麦克风共用一个互斥入口，避免移除仍在使用的识别引擎。
mod capture;
mod download;
mod engine;
mod pack;

use hanaloom_core::{
    AppError,
    maintenance::{DictationEvent, VoicePackAction, VoicePackSnapshot, VoicePackStatus as Status},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU8, Ordering},
    },
};
use tauri::{Emitter, Manager, ipc::Channel};
use tokio::sync::watch;
use uuid::Uuid;

const LISTEN: u8 = 0;
const FINISH: u8 = 1;
const CANCEL: u8 = 2;

struct State {
    view: VoicePackSnapshot,
    download: Option<watch::Sender<bool>>,
    microphone: Option<(Uuid, Arc<AtomicU8>)>,
}

impl State {
    fn publish(&mut self, app: &tauri::AppHandle, status: Status, error: Option<AppError>) {
        self.view.revision += 1;
        self.view.status = status;
        self.view.error = error;
        let _ = app.emit_to("main", "voice-pack-changed", &self.view);
    }

    fn stop(&self, id: Option<Uuid>, cancel: bool) {
        if let Some((current, control)) = &self.microphone
            && id.is_none_or(|id| id == *current)
        {
            // 切换会话或隐藏窗口时，取消优先于仍在队列中的结束请求。
            control.fetch_max(if cancel { CANCEL } else { FINISH }, Ordering::Release);
        }
    }
}

#[derive(Clone)]
pub(crate) struct Voice {
    root: PathBuf,
    state: Arc<Mutex<State>>,
}

impl Voice {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn snapshot(&self) -> VoicePackSnapshot {
        self.lock().view.clone()
    }

    pub(crate) fn cancel_microphone(&self) {
        self.lock().stop(None, true);
    }

    pub(crate) fn busy(&self) -> bool {
        let state = self.lock();
        state.download.is_some() || state.view.status == Status::Removing
    }

    pub(crate) fn attach(app: &tauri::AppHandle, data: &Path) {
        let voice = Voice {
            root: data.join("voice"),
            state: Arc::new(Mutex::new(State {
                view: VoicePackSnapshot {
                    revision: 0,
                    status: Status::Checking,
                    received: 0,
                    total: pack::TOTAL,
                    error: None,
                },
                download: None,
                microphone: None,
            })),
        };
        app.manage(voice.clone());
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let outcome = pack::inspect(&voice.root);
            voice.lock().publish(
                &app,
                outcome.as_ref().copied().unwrap_or(Status::Failed),
                outcome.err(),
            );
        });
    }

    fn manage(
        &self,
        app: tauri::AppHandle,
        action: VoicePackAction,
    ) -> Result<VoicePackSnapshot, AppError> {
        use VoicePackAction::*;
        let mut state = self.lock();
        let voice = self.clone();
        match action {
            Inspect => {}
            Download if matches!(state.view.status, Status::Missing | Status::Failed) => {
                let (tx, rx) = watch::channel(false);
                state.download = Some(tx);
                state.view.received = 0;
                state.publish(&app, Status::Downloading, None);
                tauri::async_runtime::spawn(async move {
                    let result = pack::prepare(&voice, &app, rx).await;
                    tauri::async_runtime::spawn_blocking(move || {
                        // 与取消请求共用提交点，避免界面显示未安装而目录已经生效。
                        let mut state = voice.lock();
                        state.download = None;
                        if state.view.status == Status::Cancelling {
                            state.view.received = 0;
                            state.publish(&app, Status::Missing, None);
                        } else if let Err(error) =
                            result.and_then(|stage| pack::activate(&voice.root, stage))
                        {
                            state.publish(&app, Status::Failed, Some(error));
                        } else {
                            state.publish(&app, Status::Ready, None);
                        }
                    });
                });
            }
            Cancel if matches!(state.view.status, Status::Downloading | Status::Installing) => {
                if let Some(tx) = &state.download {
                    tx.send_replace(true);
                    state.publish(&app, Status::Cancelling, None);
                }
            }
            Remove if matches!(state.view.status, Status::Ready | Status::Failed) => {
                if state.microphone.is_some() {
                    return Err(busy());
                }
                state.publish(&app, Status::Removing, None);
                tauri::async_runtime::spawn_blocking(move || {
                    let outcome = pack::remove(&voice.root);
                    let mut state = voice.lock();
                    state.view.received = 0;
                    match outcome {
                        Ok(()) => state.publish(&app, Status::Missing, None),
                        Err(error) => state.publish(&app, Status::Failed, Some(error)),
                    }
                });
            }
            _ => return Err(busy()),
        }
        Ok(state.view.clone())
    }
}

fn busy() -> AppError {
    AppError::new("voice_busy", "语音输入正在使用中，请稍后重试。")
}

fn main_only(window: &tauri::WebviewWindow) -> Result<(), AppError> {
    if window.label() != "main" {
        return Err(AppError::new("voice_window", "请在主窗口使用语音输入。"));
    }
    Ok(())
}

#[tauri::command]
pub fn voice_pack(
    window: tauri::WebviewWindow,
    action: VoicePackAction,
) -> Result<VoicePackSnapshot, AppError> {
    main_only(&window)?;
    window
        .state::<Voice>()
        .manage(window.app_handle().clone(), action)
}

#[tauri::command]
pub fn start_dictation(
    window: tauri::WebviewWindow,
    id: Uuid,
    events: Channel<DictationEvent>,
) -> Result<(), AppError> {
    main_only(&window)?;
    // 键盘焦点通常在 WebView2 子窗口。以顶层前台窗口为准，避免在聊天输入框中误拒绝。
    let foreground = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    if !window.is_visible().unwrap_or(false)
        || foreground.is_null()
        || !window.hwnd().is_ok_and(|handle| handle.0 == foreground)
        || window.is_minimized().unwrap_or(true)
    {
        return Err(AppError::new("voice_window", "请在主窗口使用语音输入。"));
    }
    let voice = window.state::<Voice>().inner().clone();
    let control = Arc::new(AtomicU8::new(LISTEN));
    {
        let mut state = voice.lock();
        if state.view.status != Status::Ready || state.microphone.is_some() {
            return Err(busy());
        }
        state.microphone = Some((id, control.clone()));
    }
    tauri::async_runtime::spawn_blocking(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            capture::listen(&voice.root, &control, &events)
        }))
        .unwrap_or_else(|_| Err(capture::unavailable()));
        let mut state = voice.lock();
        state.microphone = None;
        let event = match result {
            _ if control.load(Ordering::Acquire) == CANCEL => {
                DictationEvent::Finished { text: None }
            }
            Ok(text) => DictationEvent::Finished { text: Some(text) },
            Err(error) => {
                if error.code == "voice_integrity" || error.code == "voice_engine" {
                    state.publish(window.app_handle(), Status::Failed, Some(error.clone()));
                }
                DictationEvent::Failed { error }
            }
        };
        drop(state);
        let _ = events.send(event);
    });
    Ok(())
}

#[tauri::command]
pub fn stop_dictation(
    window: tauri::WebviewWindow,
    id: Uuid,
    cancel: bool,
) -> Result<(), AppError> {
    main_only(&window)?;
    window.state::<Voice>().lock().stop(Some(id), cancel);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_stop_cannot_finish_another_draft_or_reverse_cancellation() {
        let id = Uuid::new_v4();
        let control = Arc::new(AtomicU8::new(LISTEN));
        let state = State {
            view: VoicePackSnapshot {
                revision: 0,
                status: Status::Ready,
                received: 0,
                total: pack::TOTAL,
                error: None,
            },
            microphone: Some((id, control.clone())),
            download: None,
        };
        state.stop(Some(Uuid::new_v4()), true);
        assert_eq!(control.load(Ordering::Acquire), LISTEN);
        state.stop(Some(id), false);
        assert_eq!(control.load(Ordering::Acquire), FINISH);
        state.stop(None, true);
        state.stop(Some(id), false);
        assert_eq!(control.load(Ordering::Acquire), CANCEL);
    }
}
