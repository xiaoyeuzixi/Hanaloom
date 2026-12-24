use crate::commands::{ApplicationState, with_store};
use hanaloom_core::{Language, Theme};
use tauri::{Emitter, Manager};

#[tauri::command]
pub fn system_language() -> Language {
    #[cfg(windows)]
    {
        // 读取 Windows 显示语言。LANGID 的低十位是主语言，中文各地区共用 0x04。
        let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        if id & 0x03ff == 0x04 {
            return Language::Chinese;
        }
    }
    #[cfg(target_os = "macos")]
    if objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .is_some_and(|language| language.to_string().split(['-', '_']).next() == Some("zh"))
    {
        return Language::Chinese;
    }
    Language::English
}

pub fn english(language: Language) -> bool {
    match language {
        Language::System => system_language() == Language::English,
        Language::English => true,
        Language::Chinese => false,
    }
}

#[tauri::command]
pub async fn guide_appearance(app: tauri::AppHandle) -> (Theme, Language) {
    with_store(&app.state::<ApplicationState>(), |store| {
        let data = store.dispatch_snapshot()?;
        Ok((data.theme, data.language))
    })
    .await
    .unwrap_or_default()
}

pub async fn window_english(window: &tauri::WebviewWindow) -> bool {
    let (_, language) = guide_appearance(window.app_handle().clone()).await;
    english(language)
}

pub fn native_theme(theme: Theme) -> Option<tauri::Theme> {
    match theme {
        Theme::Light => Some(tauri::Theme::Light),
        Theme::Dark => Some(tauri::Theme::Dark),
        Theme::System => None,
    }
}

pub fn guide_title(app: &tauri::AppHandle, language: Language) -> String {
    let title = if english(language) {
        "User guide"
    } else {
        "使用指南"
    };
    format!("{title} · {}", app.package_info().name)
}

pub fn apply(app: &tauri::AppHandle, theme: Theme, language: Language) {
    for label in ["main", crate::guide::LABEL] {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_theme(native_theme(theme));
            if label == crate::guide::LABEL {
                let _ = window.set_title(&guide_title(app, language));
            }
        }
    }
    #[cfg(windows)]
    crate::lifecycle::localize_tray(app, language);
    let _ = app.emit_to(crate::guide::LABEL, "guide-appearance", (theme, language));
}
