//! 拖入与粘贴沿用同一份附件规则，路径来自主窗口的系统输入。
use crate::commands::{ApplicationState, with_store};
use base64::{Engine, engine::general_purpose::STANDARD};
use hanaloom_core::{AppError, ChatImage, DroppedAttachment, IMAGE_BYTES};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{Emitter, Manager};

pub fn present(window: &tauri::Window, event: &tauri::DragDropEvent) {
    if window.label() == "main"
        && let tauri::DragDropEvent::Drop { paths, position } = event
    {
        window.state::<DroppedPaths>().remember(paths);
        let _ = window.emit_to("main", "composer-files-dropped", (paths, position));
    }
}

#[derive(Default)]
pub struct DroppedPaths(Mutex<Vec<PathBuf>>);

impl DroppedPaths {
    pub fn remember(&self, paths: &[PathBuf]) {
        if let Ok(mut allowed) = self.0.lock() {
            paths.clone_into(&mut allowed);
        }
    }
    fn claim(&self, paths: &[PathBuf]) -> Result<(), AppError> {
        let mut allowed = self.0.lock().map_err(|_| err("无法接收拖入的附件。"))?;
        if paths.is_empty() || allowed.as_slice() != paths {
            return Err(err("这次拖放已经结束，请重新拖入。"));
        }
        allowed.clear();
        Ok(())
    }
}
fn err(text: &str) -> AppError {
    AppError::new("attachment", text)
}

#[tauri::command]
pub async fn stage_chat_image(
    state: tauri::State<'_, ApplicationState>,
    name: String,
    encoded: String,
) -> Result<ChatImage, AppError> {
    if encoded.len() > IMAGE_BYTES.div_ceil(3) * 4 {
        return Err(err("单张图片最多 8 MiB。"));
    }
    with_store(&state, move |store| {
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| err("图片数据不完整，请重新添加。"))?;
        store.stage_chat_image(&name, &bytes)
    })
    .await
}

#[tauri::command]
pub async fn discard_chat_image(
    state: tauri::State<'_, ApplicationState>,
    id: String,
) -> Result<(), AppError> {
    with_store(&state, move |store| store.discard_draft_image(&id)).await
}

#[tauri::command]
pub async fn clean_draft_images(
    state: tauri::State<'_, ApplicationState>,
    keep: Vec<String>,
) -> Result<(), AppError> {
    with_store(&state, move |store| store.clean_draft_images(&keep)).await
}

#[tauri::command]
pub async fn read_chat_image(
    state: tauri::State<'_, ApplicationState>,
    run_id: String,
    id: String,
) -> Result<String, AppError> {
    with_store(&state, move |store| {
        let image = store.chat_image_data(&run_id, &id)?;
        Ok(format!(
            "data:{};base64,{}",
            image.mime,
            STANDARD.encode(image.bytes)
        ))
    })
    .await
}

fn text_file(path: &Path, budget: usize) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > (budget * 4) as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take((budget * 4 + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let body = text.strip_prefix('\u{feff}').unwrap_or(&text);
    (!body.contains('\0') && body.chars().count() <= budget).then(|| body.to_owned())
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(meta) & 0x400 != 0 {
        return true;
    }
    meta.is_symlink()
}

fn model_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "webp"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        })
}

// 文本超出预算时仍收集同目录的原图。目录清单本身过大时整份按路径引用。
fn folder_contents(
    root: &Path,
    budget: usize,
    native_images: bool,
) -> Result<(Option<String>, Vec<PathBuf>), AppError> {
    let mut directories = vec![root.to_owned()];
    let mut parts = Some(Vec::new());
    let mut images = Vec::new();
    let mut remaining = budget;
    let mut listing_budget = 20_000usize;
    let unreadable = |_| err("无法完整读取文件夹，请检查权限或选择其中需要的文件。");
    while let Some(dir) = directories.pop() {
        for entry in fs::read_dir(dir).map_err(unreadable)? {
            let path = entry.map_err(unreadable)?.path();
            let relative = path
                .strip_prefix(root)
                .expect("子项属于所选目录")
                .to_string_lossy()
                .replace('\\', "/");
            let cost = relative.chars().count() + 8;
            let Some(room) = listing_budget.checked_sub(cost) else {
                return Ok((None, Vec::new()));
            };
            listing_budget = room;
            let meta = fs::symlink_metadata(&path).map_err(unreadable)?;
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if linked(&meta)
                || name.starts_with('.')
                || matches!(name.as_ref(), "node_modules" | "target")
            {
                parts = None;
                continue;
            }
            let is_image = native_images && meta.is_file() && model_image(&path);
            if meta.is_dir() {
                directories.push(path.clone());
            } else if is_image {
                images.push(path.clone());
                if images.len() > hanaloom_core::TURN_IMAGES {
                    return Err(err(
                        "文件夹中超过 4 张图片，请选择本轮需要的图片，或将文件夹作为项目打开。",
                    ));
                }
            }
            if parts.is_none() {
                continue;
            }
            let item = remaining.checked_sub(cost).and_then(|room| {
                remaining = room;
                if meta.is_dir() {
                    Some(format!("{relative}/"))
                } else if is_image {
                    Some(format!("《{relative}》"))
                } else {
                    text_file(&path, room).map(|content| {
                        remaining -= content.chars().count();
                        format!("《{relative}》\n{content}")
                    })
                }
            });
            if let (Some(parts), Some(item)) = (&mut parts, item) {
                parts.push(item);
            } else {
                parts = None;
            }
        }
    }
    images.sort();
    let body = parts.map(|mut parts| {
        parts.sort();
        if parts.is_empty() {
            "（空文件夹）".into()
        } else {
            parts.join("\n\n")
        }
    });
    Ok((body, images))
}

fn image_preview(path: &Path, size: u64, budget: &mut usize) -> Option<String> {
    if size == 0 || size > (*budget).min(8 * 1024 * 1024) as u64 {
        return None;
    }
    let mime = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        _ => return None,
    };
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(size + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != size {
        return None;
    }
    *budget -= bytes.len();
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

fn prepare_paths(
    paths: Vec<PathBuf>,
    budget: usize,
    native_images: Option<bool>,
) -> Result<Vec<DroppedAttachment>, AppError> {
    use std::collections::{HashSet, VecDeque};
    let native_images = native_images == Some(true);
    let mut remaining = budget.min(20_000);
    let mut preview_budget = 32 * 1024 * 1024;
    let mut image_budget = hanaloom_core::TURN_IMAGE_BYTES;
    let mut image_count = 0;
    let mut pending = VecDeque::from(paths);
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    while let Some(path) = pending.pop_front() {
        let meta =
            fs::symlink_metadata(&path).map_err(|_| err("所选的文件或文件夹已移动或无法读取。"))?;
        let link = linked(&meta);
        let identity = if link {
            path.clone()
        } else {
            fs::canonicalize(&path).map_err(|_| err("所选附件无法读取。"))?
        };
        if !seen.insert(identity) {
            continue;
        }
        let directory = meta.is_dir();
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let budget = remaining.saturating_sub(name.chars().count() + 28);
        let is_image = native_images && !link && meta.is_file() && model_image(&path);
        let location = format!(
            "本机{}路径（按当前会话权限访问）：\n{}",
            if directory { "文件夹" } else { "文件" },
            path.display()
        );
        let content = if link || is_image {
            None
        } else if directory {
            let (content, images) = folder_contents(&path, budget, native_images)?;
            let with_images = !images.is_empty();
            for image in images.into_iter().rev() {
                pending.push_front(image);
            }
            content
                .map(|body| {
                    if with_images {
                        format!("{location}\n\n{body}")
                    } else {
                        body
                    }
                })
                .filter(|body| body.chars().count() <= budget)
        } else {
            text_file(&path, budget)
        };
        let preview = if is_image {
            image_count += 1;
            if image_count > hanaloom_core::TURN_IMAGES {
                return Err(err("每条消息最多添加 4 张图片，请选择本轮需要的文件。"));
            }
            if meta.len() > IMAGE_BYTES as u64 {
                return Err(err(&format!("{name} 超过单张 8 MiB，请选择较小的图片。")));
            }
            if meta.len() > image_budget as u64 {
                return Err(err("本条消息的图片合计超过 16 MiB，请分次发送。"));
            }
            Some(
                image_preview(&path, meta.len(), &mut image_budget)
                    .ok_or_else(|| err(&format!("无法读取图片 {name}，请重新选择。")))?,
            )
        } else if !link && meta.is_file() {
            image_preview(&path, meta.len(), &mut preview_budget)
        } else {
            None
        };
        let reference = content.is_none();
        let body = content.unwrap_or(location);
        if !is_image {
            remaining = remaining
                .checked_sub(body.chars().count() + name.chars().count() + 20)
                .ok_or_else(|| err("附件合计超过单条消息容量，请分次添加。"))?;
        }
        items.push(DroppedAttachment {
            preview,
            name,
            directory,
            reference,
            body,
        });
    }
    Ok(items)
}

#[tauri::command]
pub async fn pick_attachment_folder(
    window: tauri::WebviewWindow,
    budget: usize,
    native_images: Option<bool>,
) -> Result<Vec<DroppedAttachment>, AppError> {
    use tauri_plugin_dialog::DialogExt;
    if window.label() != "main" {
        return Err(err("请在主窗口添加文件夹。"));
    }
    let title = if crate::appearance::window_english(&window).await {
        "Add folder"
    } else {
        "添加文件夹"
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Some(folder) = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title(title)
            .blocking_pick_folder()
        else {
            return Ok(Vec::new());
        };
        let path = folder.into_path().map_err(|_| err("请选择本机文件夹。"))?;
        prepare_paths(vec![path], budget, native_images)
    })
    .await
    .map_err(|_| err("读取附件的任务已中断。"))?
}

#[tauri::command]
pub async fn prepare_drop(
    state: tauri::State<'_, DroppedPaths>,
    paths: Vec<PathBuf>,
    budget: usize,
    native_images: Option<bool>,
) -> Result<Vec<DroppedAttachment>, AppError> {
    state.claim(&paths)?;
    tauri::async_runtime::spawn_blocking(move || prepare_paths(paths, budget, native_images))
        .await
        .map_err(|_| err("读取附件的任务已中断。"))?
}

#[tauri::command]
pub async fn prepare_clipboard(
    webview: tauri::Webview,
    budget: usize,
    native_images: Option<bool>,
) -> Result<Vec<DroppedAttachment>, AppError> {
    if webview.label() != "main" {
        return Err(err("请在主窗口的输入框中粘贴附件。"));
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        // WebView2 子窗口接收键盘输入，Tauri 的窗口焦点可能仍为 false。
        let window = webview.window().hwnd().map(|handle| handle.0).ok();
        if window != Some(unsafe { GetForegroundWindow() }) {
            return Err(err("请在主窗口的输入框中粘贴附件。"));
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        prepare_paths(clipboard_paths(budget)?, budget, native_images)
    })
    .await
    .map_err(|_| err("读取附件的任务已中断。"))?
}

#[cfg(not(windows))]
fn clipboard_paths(_: usize) -> Result<Vec<PathBuf>, AppError> {
    Ok(Vec::new())
}

#[cfg(windows)]
fn clipboard_paths(budget: usize) -> Result<Vec<PathBuf>, AppError> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{
        System::{
            DataExchange::{
                CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
            },
            Ole::CF_HDROP,
        },
        UI::Shell::DragQueryFileW,
    };

    struct Clipboard;
    impl Drop for Clipboard {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    let format = u32::from(CF_HDROP);
    if unsafe { IsClipboardFormatAvailable(format) } == 0 {
        return Ok(Vec::new());
    }
    if unsafe { OpenClipboard(std::ptr::null_mut()) } == 0 {
        return Err(err("剪贴板正在被占用，请再粘贴一次。"));
    }
    let _clipboard = Clipboard;
    // 句柄由剪贴板持有。此处只复制路径，在读取文件前释放剪贴板锁。
    let handle = unsafe { GetClipboardData(format) };
    let invalid = || err("无法读取剪贴板中的文件，请重新复制后粘贴。");
    if handle.is_null() {
        return Err(invalid());
    }
    let count = unsafe { DragQueryFileW(handle, u32::MAX, std::ptr::null_mut(), 0) };
    if count as usize > budget.min(20_000) / 20 + 4 {
        return Err(err("附件合计超过单条消息容量，请分次添加。"));
    }
    (0..count)
        .map(|index| {
            let len = unsafe { DragQueryFileW(handle, index, std::ptr::null_mut(), 0) };
            if !(1..=32_767).contains(&len) {
                return Err(invalid());
            }
            let mut buffer = vec![0; len as usize + 1];
            if unsafe { DragQueryFileW(handle, index, buffer.as_mut_ptr(), len + 1) } != len {
                return Err(invalid());
            }
            let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len as usize]));
            path.is_absolute().then_some(path).ok_or_else(invalid)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_folder_stages_three_originals_once_in_path_order() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("参考图");
        fs::create_dir_all(root.join("细节")).unwrap();
        fs::write(root.join("设计说明.txt"), "确认方案后再制作").unwrap();
        let names = ["a.png", "b.PNG", "细节/c.png"];
        let originals = [
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgaGAAAAEEAIFw9selAAAAAElFTkSuQmCC",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYPgPAAEDAQAIicLsAAAAAElFTkSuQmCC",
        ].map(|data| STANDARD.decode(data).unwrap());
        for (name, png) in names.iter().zip(&originals).rev() {
            fs::write(root.join(name), png).unwrap();
        }
        let paths = vec![root.clone(), root.join(names[1])];
        let items = prepare_paths(paths, 20_000, Some(true)).unwrap();
        assert_eq!(items.len(), 4);
        assert!(items[0].directory && items[0].body.contains("确认方案后再制作"));
        let store = hanaloom_core::Store::open(&temp.path().join("chat.db")).unwrap();
        for ((item, name), png) in items[1..]
            .iter()
            .zip(["a.png", "b.PNG", "c.png"])
            .zip(originals)
        {
            assert_eq!(item.name, name);
            let data = item
                .preview
                .as_ref()
                .unwrap()
                .strip_prefix("data:image/png;base64,")
                .unwrap();
            let bytes = STANDARD.decode(data).unwrap();
            assert_eq!(bytes, png);
            let image = store.stage_chat_image(name, &bytes).unwrap();
            assert_eq!(image.name, name);
            store.discard_draft_image(&image.id).unwrap();
        }
    }

    #[test]
    fn oversized_image_sets_are_reported_before_staging() {
        let temp = tempfile::tempdir().unwrap();
        for i in 0..=hanaloom_core::TURN_IMAGES {
            fs::write(temp.path().join(format!("{i}.png")), [i as u8]).unwrap();
        }
        let error = prepare_paths(vec![temp.path().into()], 20_000, Some(true))
            .err()
            .unwrap();
        assert!(error.message.contains("4 张"));
    }
}
