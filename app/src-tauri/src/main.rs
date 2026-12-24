#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app_update;
mod appearance;
mod attachments;
#[cfg(windows)]
mod browser;
mod chat;
mod commands;
#[cfg(windows)]
mod control_history;
#[cfg(windows)]
mod desktop;
mod extensions;
mod file_export;
mod guide;
mod integrations;
mod lifecycle;
mod maintenance;
mod mcp;
mod preset_catalog;
mod research;
mod studio;
mod tools;
mod validation;
#[cfg(all(windows, target_arch = "x86_64"))]
mod voice;
mod workspace;

use commands::ApplicationState;
use hanaloom_core::Store;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};

#[cfg(windows)]
fn set_shell_icon(handle: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, ICON_BIG, ICON_SMALL, ICON_SMALL2, LoadIconW,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW,
        SetWindowLongW, SetWindowPos, WM_GETICON, WM_SETICON, WS_EX_DLGMODALFRAME,
    };

    unsafe extern "system" fn shell_icon(
        window: HWND,
        message: u32,
        kind: usize,
        parameter: isize,
        _: usize,
        icon: usize,
    ) -> isize {
        if message == WM_GETICON && matches!(kind as u32, ICON_BIG | ICON_SMALL2) {
            return icon as isize;
        }
        unsafe { DefSubclassProc(window, message, kind, parameter) }
    }

    // 壳层查询同一份内嵌图标。原生标题栏的图标槽继续留空。
    unsafe {
        let style = GetWindowLongW(handle, GWL_EXSTYLE);
        SetWindowLongW(handle, GWL_EXSTYLE, style | WS_EX_DLGMODALFRAME as i32);
        SendMessageW(handle, WM_SETICON, ICON_SMALL as usize, 0);
        SetWindowPos(
            handle,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        );
        let module = GetModuleHandleW(std::ptr::null());
        let resource = tauri::utils::platform::WINDOWS_APP_ICON_RESOURCE_ID as usize as *const u16;
        let icon = LoadIconW(module, resource);
        if !icon.is_null() {
            SetWindowSubclass(handle, Some(shell_icon), 0, icon as usize);
        }
    }
}

// 桌面、后台和 MCP 在打开 WebView 或数据库前选定同一份用户目录。
// 已安装版本可能还有 SQLite 日志、浏览器资料和工具路径，沿用原目录避免拆开这些文件。
#[cfg(windows)]
fn use_existing_profile(root: &std::path::Path, identifier: &mut String) {
    const PREVIOUS: &str = "cn.hanabi.orchestrator";
    if identifier == "cn.hanaloom.desktop"
        && !hanaloom_core::database_path(&root.join(&*identifier)).exists()
        && hanaloom_core::database_path(&root.join(PREVIOUS)).is_file()
    {
        *identifier = PREVIOUS.to_owned();
    }
}

#[cfg(all(windows, test))]
#[test]
fn profile_selection_is_shared_and_never_redirects_an_isolated_build() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let select = |name: &str| {
        let mut id = name.to_owned();
        use_existing_profile(root, &mut id);
        id
    };
    let current = "cn.hanaloom.desktop";
    let previous = "cn.hanabi.orchestrator";
    let qa = "cn.hanaloom.qa.isolated";
    assert_eq!(select(current), current);
    std::fs::create_dir(root.join(previous)).unwrap();
    std::fs::write(root.join(previous).join("lyra.db"), []).unwrap();
    assert_eq!(select(current), previous);
    assert_eq!(select(qa), qa);
    std::fs::create_dir(root.join(current)).unwrap();
    std::fs::write(root.join(current).join(hanaloom_core::DATABASE_NAME), []).unwrap();
    assert_eq!(select(current), current);
}

fn main() {
    #[cfg(windows)]
    hanaloom_integrations::workspace_host::run_if_requested();
    let context = tauri::generate_context!();
    #[cfg(windows)]
    let (context, background, updated) = {
        let mut context = context;
        if let Some(root) = dirs::data_local_dir() {
            use_existing_profile(&root, &mut context.config_mut().identifier);
        }
        let arg = std::env::args_os().nth(1);
        if arg.as_deref() == Some(std::ffi::OsStr::new("--mcp")) {
            std::process::exit(mcp::bridge_main(context.config()));
        }
        let updated = arg.as_deref() == Some(std::ffi::OsStr::new(app_update::RESTART_ARG));
        if !updated
            && dirs::data_local_dir().is_some_and(|root| {
                app_update::installation_running(&root.join(&context.config().identifier))
            })
        {
            return;
        }
        let background = arg.as_deref() == Some(std::ffi::OsStr::new(mcp::BACKGROUND_ARG));
        if background {
            if let Err(error) = mcp::check_background_start(context.config()) {
                eprintln!("{}", error.message);
                std::process::exit(2);
            }
            for window in &mut context.config_mut().app.windows {
                window.visible = false;
            }
        }
        (context, background, updated)
    };
    #[cfg(not(windows))]
    let (background, updated) = (false, false);
    let builder = tauri::Builder::default()
        .manage(preset_catalog::CheckedCatalog::default())
        .manage(attachments::DroppedPaths::default())
        .on_window_event(|window, event| {
            #[cfg(all(windows, target_arch = "x86_64"))]
            if window.label() == "main"
                && matches!(
                    event,
                    tauri::WindowEvent::Destroyed
                        | tauri::WindowEvent::CloseRequested { .. }
                        | tauri::WindowEvent::Focused(false)
                )
                && let Some(voice) = window.try_state::<voice::Voice>()
            {
                voice.cancel_microphone();
            }
            if window.label() == "main"
                && let tauri::WindowEvent::DragDrop(drop) = event
            {
                attachments::present(window, drop);
            }
        })
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.get(1).is_none_or(|arg| arg != mcp::BACKGROUND_ARG) {
                let _ = lifecycle::show_main(app);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init());
    #[cfg(windows)]
    let builder = builder
        .plugin(lifecycle::single_main_window())
        .plugin(tauri_plugin_updater::Builder::new().build());
    let result = builder
        .setup(move |app| {
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                if let Ok(handle) = window.hwnd() {
                    set_shell_icon(handle.0);
                }
                window.with_webview(|webview| {
                    // 在 WebView2 所属的 UI 线程设置，仅关闭浏览器默认菜单。
                    unsafe {
                        if let Ok(settings) = webview
                            .controller()
                            .CoreWebView2()
                            .and_then(|view| view.Settings())
                        {
                            let _ = settings.SetAreDefaultContextMenusEnabled(false);
                        }
                    }
                })?;
            }
            let data_dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            hanaloom_integrations::installer::init_node_runtime(&data_dir);
            use hanaloom_integrations::diagnostics::{DiagnosticEvent, Diagnostics};
            let diagnostics = Arc::new(Diagnostics::new(&data_dir));
            #[cfg(windows)]
            let (app_updates, resuming) = app_update::AppUpdates::load(app.handle(), &data_dir);
            #[cfg(not(windows))]
            let resuming = false;
            #[cfg(windows)]
            let mut desktop_tools = hanaloom_core::DesktopTools::default();
            // 启动失败也保留窗口，让用户能看到可处理的错误。
            let database = hanaloom_core::database_path(&data_dir);
            let mut language = hanaloom_core::Language::default();
            let store = Store::open(&database).and_then(|mut store| {
                if background {
                    store.require_external_access()?;
                }
                store.adopt_bundled_catalog()?;
                tools::recover(&mut store)?;
                store.recover_chats()?;
                let mut initial = store.snapshot()?;
                if !background && !updated && !resuming {
                    initial = store.apply(hanaloom_core::Mutation {
                        expected_revision: initial.revision,
                        command: hanaloom_core::Command::NewChat { project_id: None },
                    })?;
                }
                #[cfg(windows)]
                {
                    desktop_tools = initial.desktop_tools;
                }
                language = initial.language;
                appearance::apply(app.handle(), initial.theme, language);
                Ok(store)
            });
            diagnostics.record(if store.is_ok() {
                DiagnosticEvent::ApplicationStarted
            } else {
                DiagnosticEvent::StorageUnavailable
            });
            if background && let Err(error) = &store {
                return Err(error.clone().into());
            }
            let readable = store
                .as_ref()
                .map(|_| Arc::new(hanaloom_core::ReadStore::new(database)))
                .map_err(Clone::clone);
            let shared = Arc::new(Mutex::new(store));
            let accounts_window = app.handle().clone();
            let previews = app.handle().clone();
            let task_window = app.handle().clone();
            let workspace = app.handle().clone();
            let chat = hanaloom_integrations::chat_service::ChatService::new(
                Arc::clone(&shared),
                data_dir.join("runs"),
            )
            .with_diagnostics(Arc::clone(&diagnostics))
            .with_state_notifications(move |revision| {
                let _ = task_window.emit("state-committed", revision);
            })
            .with_account_notifications(move |service_id| {
                if let Some(id) = service_id {
                    let _ = accounts_window.emit("provider-balance-changed", id);
                } else {
                    let _ = accounts_window.emit("accounts-changed", ());
                }
            })
            .with_preview_notifications(move |id| {
                let _ = previews.emit("chat-preview", id);
            })
            .with_workspace_notifications(move |session| {
                let _ = workspace.emit("workspace-changed", session);
            });
            #[cfg(windows)]
            let chat = {
                let control = browser::BrowserControl::new(app.handle().clone());
                let desktop = desktop::DesktopControl::new(app.handle().clone(), data_dir.clone());
                control.configure(desktop_tools);
                desktop.set_enabled(desktop_tools.desktop_control);
                app.manage(control.clone());
                app.manage(desktop.clone());
                chat.with_browser(Arc::new(control))
                    .with_desktop(Arc::new(desktop))
            };
            app.manage(chat);
            app.manage(ApplicationState(shared, readable));
            app.manage(diagnostics);
            #[cfg(all(windows, target_arch = "x86_64"))]
            voice::Voice::attach(app.handle(), &data_dir);
            app.manage(tools::ToolState::new(data_dir));
            #[cfg(windows)]
            if background {
                app.manage(Arc::new(lifecycle::BackgroundIdle::new()));
            }
            #[cfg(windows)]
            app.manage(lifecycle::BackgroundAvailable(
                lifecycle::setup_tray(app.handle(), language).is_ok(),
            ));
            #[cfg(windows)]
            app.manage(app_updates);
            if !mcp::attach(app.handle()) && background {
                return Err(std::io::Error::other("无法启动本机 MCP 服务。").into());
            }
            #[cfg(windows)]
            app.state::<app_update::AppUpdates>()
                .check_at_startup(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            guide::open_usage_guide,
            appearance::system_language,
            appearance::guide_appearance,
            guide::start_guide_tour,
            attachments::prepare_drop,
            attachments::pick_attachment_folder,
            attachments::prepare_clipboard,
            attachments::stage_chat_image,
            attachments::discard_chat_image,
            attachments::clean_draft_images,
            attachments::read_chat_image,
            commands::snapshot,
            lifecycle::window_work,
            lifecycle::hide_main,
            lifecycle::close_main,
            lifecycle::exit_hanaloom,
            #[cfg(windows)]
            app_update::app_update,
            #[cfg(all(windows, target_arch = "x86_64"))]
            voice::voice_pack,
            #[cfg(all(windows, target_arch = "x86_64"))]
            voice::start_dictation,
            #[cfg(all(windows, target_arch = "x86_64"))]
            voice::stop_dictation,
            #[cfg(windows)]
            browser::commands::browser_page,
            #[cfg(windows)]
            browser::commands::browser_control,
            #[cfg(windows)]
            browser::commands::browser_task_preview,
            #[cfg(windows)]
            browser::browser_layout,
            #[cfg(windows)]
            desktop::desktop_windows,
            #[cfg(windows)]
            desktop::desktop_prepare,
            #[cfg(windows)]
            desktop::desktop_control,
            #[cfg(windows)]
            desktop::desktop_preview,
            #[cfg(windows)]
            control_history::control_history,
            workspace::workspace_read,
            studio::studio_read,
            studio::studio_write,
            workspace::workspace_action,
            extensions::extension_import,
            extensions::skill_discover,
            extensions::skill_import_github,
            extensions::skill_remove_many,
            extensions::extension_connect,
            extensions::extension_change,
            extensions::extension_probe,
            research::search_save,
            research::search_verify,
            research::save_web_sources,
            research::conversation_document,
            research::save_conversation_document,
            research::read_web_page,
            commands::session_delete_scope,
            commands::history_search,
            commands::history_before,
            validation::validation_report,
            validation::validation_report_available,
            validation::validation_sessions,
            validation::validation_transcript,
            commands::usage_overview,
            commands::open_project_folder,
            commands::mutate,
            chat::chat_page,
            chat::agent_flow,
            chat::task_runs,
            chat::task_activity,
            chat::task_results,
            chat::team_posts,
            chat::discussion_feedback,
            chat::edit_message_queue,
            chat::run_activity,
            chat::start_task,
            chat::chat_preview,
            chat::member_inspection,
            chat::session_usage,
            chat::chat_start,
            mcp::external_mcp_settings,
            mcp::protect_navigation,
            mcp::set_external_mcp_access,
            mcp::external_mcp_config,
            chat::chat_cancel,
            chat::preview_prompt,
            integrations::integration_inventory,
            integrations::model_preset_matches,
            maintenance::run_cache,
            maintenance::save_diagnostics,
            integrations::accounts_list,
            integrations::accounts_sync,
            integrations::account_activate,
            integrations::account_login,
            integrations::account_refresh,
            integrations::provider_balance,
            integrations::cached_provider_balance,
            integrations::preview_provider_models,
            integrations::save_provider,
            integrations::import_native,
            integrations::discover_models,
            integrations::discover_native_models,
            integrations::refresh_tool_models,
            integrations::add_model,
            integrations::test_model,
            integrations::provider_references,
            integrations::remove_provider,
            tools::check_tool_updates,
            tools::tool_updates_checking,
            tools::install_tool,
            tools::uninstall_tool,
            tools::cancel_tool_install
        ])
        .run(context);
    if result.is_err() {
        eprintln!("Hanaloom 无法启动，请检查系统 WebView 与应用目录权限。");
    }
}
