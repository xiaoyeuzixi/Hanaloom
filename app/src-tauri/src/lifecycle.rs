use crate::commands::{ApplicationState, with_store};
use hanaloom_core::{AppError, Store};
use tauri::{Emitter, Manager, State};

#[cfg(windows)]
mod idle;
#[cfg(windows)]
pub(crate) use idle::BackgroundIdle;

#[cfg(windows)]
#[derive(Default)]
pub struct BackgroundAvailable(pub bool);

#[cfg(windows)]
pub(crate) fn single_main_window<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
    };

    struct MainWindowLock(usize);
    impl tauri::Resource for MainWindowLock {}
    impl Drop for MainWindowLock {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0 as _) };
        }
    }

    tauri::plugin::Builder::new("hanaloom-main-window")
        .setup(|app, _| {
            // 数据目录和应用标识不同的构建也共享同一个 Windows 主窗口名额。
            let name: Vec<u16> = r"Local\cn.hanabi.orchestrator.main-window"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            let error = unsafe { GetLastError() };
            if handle.is_null() {
                return Err(std::io::Error::from_raw_os_error(error as i32).into());
            }
            let lock = MainWindowLock(handle as usize);
            if error == ERROR_ALREADY_EXISTS {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "主窗口已在运行。",
                )
                .into());
            }
            app.resources_table().add(lock);
            Ok(())
        })
        .build()
}

pub fn show_main(app: &tauri::AppHandle) -> Result<bool, AppError> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| AppError::new("window_missing", "主窗口已关闭，请重新启动应用。"))?;
    #[cfg(windows)]
    if let Some(idle) = app.try_state::<std::sync::Arc<BackgroundIdle>>() {
        idle.keep_open()?;
    }
    let failure = |_| AppError::new("window_unavailable", "无法恢复主窗口，请从任务栏打开。");
    window.show().map_err(failure)?;
    if window.is_minimized().map_err(failure)? {
        window.unminimize().map_err(failure)?;
    }
    #[cfg(windows)]
    recover_main_position(&window).map_err(failure)?;
    // Windows 可能保留其他应用的前台焦点。回执只确认实际可见状态。
    let _ = window.set_focus();
    window.is_visible().map_err(failure)
}

#[cfg(windows)]
fn title_reachable(x: i32, y: i32, width: u32, area: (i32, i32, u32, u32)) -> bool {
    let (left, top, w, h) = area;
    let x = i64::from(x);
    let y = i64::from(y);
    let left = i64::from(left);
    let top = i64::from(top);
    let visible_width = (x + i64::from(width)).min(left + i64::from(w)) - x.max(left);
    let visible_height = (y + 40).min(top + i64::from(h)) - y.max(top);
    visible_width >= 96 && visible_height >= 16
}

/// 只在用户要求打开窗口、且没有任何屏幕容得下可拖动的标题栏时复位。保留正常的副屏位置。
#[cfg(windows)]
fn recover_main_position(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    if window.is_maximized()? || window.is_fullscreen()? {
        return Ok(());
    }
    let pos = window.outer_position()?;
    let size = window.outer_size()?;
    let displays = window.available_monitors()?;
    if displays.is_empty()
        || displays.iter().any(|display| {
            let area = display.work_area();
            title_reachable(
                pos.x,
                pos.y,
                size.width,
                (
                    area.position.x,
                    area.position.y,
                    area.size.width,
                    area.size.height,
                ),
            )
        })
    {
        return Ok(());
    }
    let primary = window.primary_monitor()?;
    let screen = primary.as_ref().unwrap_or(&displays[0]).work_area();
    window.set_position(tauri::PhysicalPosition::new(
        screen.position.x + (screen.size.width.saturating_sub(size.width) / 2) as i32,
        screen.position.y + (screen.size.height.saturating_sub(size.height) / 2) as i32,
    ))
}

#[cfg(windows)]
struct TrayItems {
    open: tauri::menu::MenuItem<tauri::Wry>,
    exit: tauri::menu::MenuItem<tauri::Wry>,
}

#[cfg(windows)]
fn tray_labels(app: &tauri::AppHandle, language: hanaloom_core::Language) -> (String, String) {
    let name = &app.package_info().name;
    if crate::appearance::english(language) {
        (format!("Open {name}"), format!("Quit {name}…"))
    } else {
        (format!("打开 {name}"), format!("退出 {name}…"))
    }
}

#[cfg(windows)]
pub fn localize_tray(app: &tauri::AppHandle, language: hanaloom_core::Language) {
    if let Some(items) = app.try_state::<TrayItems>() {
        let (open, exit) = tray_labels(app, language);
        let _ = items.open.set_text(open);
        let _ = items.exit.set_text(exit);
    }
}

#[cfg(windows)]
pub fn setup_tray(app: &tauri::AppHandle, language: hanaloom_core::Language) -> tauri::Result<()> {
    use tauri::{
        menu::{Menu, MenuItem},
        tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    };

    let name = &app.package_info().name;
    let (open_text, exit_text) = tray_labels(app, language);
    let open = MenuItem::with_id(app, "hanaloom-open", open_text, true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "hanaloom-exit", exit_text, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &exit])?;
    let mut builder = TrayIconBuilder::with_id("hanaloom")
        .tooltip(name)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let _ = show_main(tray.app_handle());
            }
        })
        .on_menu_event(|app, item| match item.id().as_ref() {
            "hanaloom-open" => {
                let _ = show_main(app);
            }
            "hanaloom-exit" if show_main(app).is_ok() => {
                let _ = app.emit("request-app-exit", ());
            }
            _ => (),
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    app.manage(TrayItems { open, exit });
    Ok(())
}

#[tauri::command]
pub async fn window_work(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
) -> Result<serde_json::Value, AppError> {
    let count =
        with_store(&state, |store| store.active_work_count()).await? + u32::from(update_busy(&app));
    #[cfg(windows)]
    let can_hide = app.state::<BackgroundAvailable>().0;
    #[cfg(not(windows))]
    let can_hide = {
        let _ = app;
        false
    };
    Ok(serde_json::json!({"count":count,"canHide":can_hide}))
}

#[tauri::command]
pub fn hide_main(app: tauri::AppHandle) -> Result<(), AppError> {
    #[cfg(windows)]
    if app.state::<BackgroundAvailable>().0 {
        #[cfg(target_arch = "x86_64")]
        app.state::<crate::voice::Voice>().cancel_microphone();
        app.state::<crate::desktop::DesktopControl>().clear_all();
        app.state::<crate::browser::BrowserControl>()
            .clear_authorizations();
        return app
            .get_webview_window("main")
            .ok_or_else(|| AppError::new("window_missing", "主窗口已关闭。"))?
            .hide()
            .map_err(|_| AppError::new("window_unavailable", "暂时无法收起主窗口。"));
    }
    let _ = app;
    Err(AppError::new(
        "background_unavailable",
        "系统托盘暂时不可用，主窗口仍可使用。",
    ))
}

#[tauri::command]
pub async fn close_main(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    behavior: hanaloom_core::WindowCloseBehavior,
    remember: bool,
    stop_work: Option<bool>,
) -> Result<(), AppError> {
    use hanaloom_core::WindowCloseBehavior::{Ask, Background, Exit};
    let stop_work = stop_work.unwrap_or(false);
    match behavior {
        Ask => return Err(AppError::new("close_action", "请选择关闭方式。")),
        Exit if !remember && !stop_work => return exit_hanaloom(app, state).await,
        Background if !remember => return hide_main(app),
        _ => {}
    }
    let runtime = app.clone();
    let shared = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = shared
            .lock()
            .map_err(|_| AppError::new("state", "状态服务暂不可用。"))?;
        let store = guard.as_mut().map_err(|error| error.clone())?;
        if behavior == Exit {
            if stop_work {
                store.stop_work_for_exit()?;
            } else {
                require_idle(store)?;
                ensure_updates_idle(&runtime)?;
            }
        } else {
            hide_main(runtime.clone())?;
        }
        let revision = if remember {
            let snapshot = store.snapshot()?;
            Some(
                store
                    .apply(hanaloom_core::Mutation {
                        expected_revision: snapshot.revision,
                        command: hanaloom_core::Command::SetWindowCloseBehavior { behavior },
                    })?
                    .revision,
            )
        } else {
            None
        };
        if behavior == Exit {
            let store = std::mem::replace(&mut *guard, Err(exiting()));
            drop(guard);
            drop(store);
            if stop_work {
                runtime
                    .state::<hanaloom_integrations::chat_service::ChatService>()
                    .signal_exit();
                runtime.state::<crate::tools::ToolState>().signal_exit();
            }
            finish_exit(&runtime);
        } else if let Some(revision) = revision {
            let _ = runtime.emit("state-committed", revision);
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|_| Err(AppError::new("worker", "关闭操作已中断。")))
    .inspect_err(|_| {
        if behavior == Background {
            let _ = show_main(&app);
        }
    })
}

pub(crate) fn exiting() -> AppError {
    AppError::new("app_exiting", "应用正在退出，请重新打开后重试。")
}

fn update_busy(app: &tauri::AppHandle) -> bool {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if app
        .try_state::<crate::voice::Voice>()
        .is_some_and(|voice| voice.busy())
    {
        return true;
    }
    #[cfg(windows)]
    return app
        .try_state::<crate::app_update::AppUpdates>()
        .is_some_and(|updates| updates.busy());
    #[cfg(not(windows))]
    {
        let _ = app;
        false
    }
}

pub(crate) fn require_idle(store: &Store) -> Result<(), AppError> {
    if store.active_work_count()? == 0 {
        return Ok(());
    }
    Err(AppError::new(
        "work_active",
        "仍有任务或安装操作在运行，请先在对应会话或设置中停止。",
    ))
}

fn ensure_updates_idle(app: &tauri::AppHandle) -> Result<(), AppError> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if app
        .try_state::<crate::voice::Voice>()
        .is_some_and(|voice| voice.busy())
    {
        return Err(AppError::new(
            "work_active",
            "语音包正在处理，请在设置中取消或等待完成。",
        ));
    }
    if update_busy(app) {
        return Err(AppError::new(
            "work_active",
            "正在检查或下载应用更新，请等待完成或在设置中取消下载。",
        ));
    }
    Ok(())
}

fn finish_exit(app: &tauri::AppHandle) {
    #[cfg(windows)]
    {
        app.state::<crate::desktop::DesktopControl>().clear_all();
        app.state::<crate::browser::BrowserControl>()
            .clear_authorizations();
    }
    app.exit(0);
}

#[tauri::command]
pub async fn exit_hanaloom(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
) -> Result<(), AppError> {
    let shared = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = shared
            .lock()
            .map_err(|_| AppError::new("state", "状态服务暂不可用。"))?;
        if let Ok(store) = guard.as_ref() {
            require_idle(store)?;
        }
        ensure_updates_idle(&app)?;
        // 原子地停止接受调用，避免在确认退出后另一个客户端刚好派发任务。
        let store = std::mem::replace(&mut *guard, Err(exiting()));
        drop(guard);
        drop(store);
        finish_exit(&app);
        Ok(())
    })
    .await
    .map_err(|_| AppError::new("worker", "退出请求已中断。"))?
}

#[cfg(all(windows, test))]
mod tests {
    use super::title_reachable;

    #[test]
    fn window_must_leave_a_draggable_part_of_the_title_on_a_real_monitor() {
        let main = (0, 0, 2560, 1400);
        let left = (-1920, -80, 1920, 1040);
        assert!(!title_reachable(-1380, 30, 1180, main));
        assert!(title_reachable(-1380, 30, 1180, left));
        assert!(title_reachable(-8, -8, 1180, main));
        assert!(title_reachable(1560, 400, 1180, main));
        assert!(!title_reachable(2540, 400, 1180, main));
        assert!(!title_reachable(500, -130, 1180, main));
        assert!(!title_reachable(500, 1520, 1180, main));
    }
}
