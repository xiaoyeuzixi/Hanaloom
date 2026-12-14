use super::exiting;
use crate::commands::ApplicationState;
use hanaloom_core::AppError;
use std::{
    collections::HashMap,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use tokio::sync::Semaphore;
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

const IDLE_LIMIT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Activity {
    clients: HashMap<u32, OwnedHandle>,
    idle_since: Option<Instant>,
}

enum Mode {
    Monitoring(Activity),
    KeepOpen,
    Exiting,
}

pub(crate) struct BackgroundIdle(Mutex<Mode>);

impl BackgroundIdle {
    pub fn new() -> Self {
        Self(Mutex::new(Mode::Monitoring(Activity::default())))
    }

    pub fn keep_open(&self) -> Result<(), AppError> {
        let mut mode = self.0.lock().map_err(|_| exiting())?;
        if matches!(*mode, Mode::Exiting) {
            return Err(exiting());
        }
        *mode = Mode::KeepOpen;
        Ok(())
    }

    pub fn connected(&self, pid: Option<u32>) {
        let Ok(mut mode) = self.0.lock() else {
            return;
        };
        let Mode::Monitoring(activity) = &mut *mode else {
            return;
        };
        activity.idle_since = None;
        if let Some(pid) = pid
            && !activity.clients.get(&pid).is_some_and(alive)
        {
            // 保留进程句柄，PID 被系统复用时也能判断原客户端是否结束。
            let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
            if !handle.is_null() {
                activity
                    .clients
                    .insert(pid, unsafe { OwnedHandle::from_raw_handle(handle) });
            }
        }
    }

    pub fn watch(self: Arc<Self>, app: AppHandle, slots: Arc<Semaphore>, capacity: u32) {
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let (idle, owner, slots) = (self.clone(), app.clone(), slots.clone());
                match tauri::async_runtime::spawn_blocking(move || {
                    idle.check(&owner, slots, capacity)
                })
                .await
                {
                    Ok(true) => (),
                    _ => break,
                }
            }
        });
    }

    fn check(&self, app: &AppHandle, slots: Arc<Semaphore>, capacity: u32) -> bool {
        let Ok(mut mode) = self.0.lock() else {
            return false;
        };
        let Mode::Monitoring(activity) = &mut *mode else {
            return false;
        };
        activity.clients.retain(|_, handle| alive(handle));
        let Ok(_quiet) = slots.try_acquire_many_owned(capacity) else {
            activity.idle_since = None;
            return true;
        };
        let state = app.state::<ApplicationState>();
        let Ok(mut store) = state.0.try_lock() else {
            activity.idle_since = None;
            return true;
        };
        if !activity.clients.is_empty()
            || super::update_busy(app)
            || !store
                .as_ref()
                .is_ok_and(|store| matches!(store.active_work_count(), Ok(0)))
        {
            activity.idle_since = None;
            return true;
        }
        if activity
            .idle_since
            .get_or_insert_with(Instant::now)
            .elapsed()
            < IDLE_LIMIT
        {
            return true;
        }
        // 所有管道请求已完成。持有状态锁时关闭新任务入口，再结束进程。
        let previous = std::mem::replace(&mut *store, Err(exiting()));
        *mode = Mode::Exiting;
        drop(store);
        drop(mode);
        drop(previous);
        app.exit(0);
        false
    }
}

fn alive(handle: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
}
