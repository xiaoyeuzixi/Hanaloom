use super::error;
use hanaloom_core::{AppError, desktop::DesktopWindow};
use serde_json::{Value, json};
use std::{
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
    sync::{Arc, OnceLock},
};
use windows_capture::window::Window;
use windows_sys::Win32::{
    Foundation::{FILETIME, HWND},
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging::{
        GetAncestor, GetForegroundWindow, GetPropW, GetWindowThreadProcessId, IsIconic, IsWindow,
        IsWindowVisible, RemovePropW, SW_RESTORE, SetForegroundWindow, SetPropW, ShowWindowAsync,
    },
};

fn property() -> &'static (String, Vec<u16>) {
    static PROPERTY: OnceLock<(String, Vec<u16>)> = OnceLock::new();
    PROPERTY.get_or_init(|| {
        let name = format!("Hanaloom.Desktop.{}", uuid::Uuid::new_v4());
        let wide = name.encode_utf16().chain([0]).collect();
        (name, wide)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    handle: usize,
    pub pid: u32,
    thread: u32,
    created: u64,
}

impl Identity {
    pub fn hwnd(self) -> HWND {
        self.handle as HWND
    }

    pub fn matches(self, hwnd: HWND) -> bool {
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        thread == self.thread && pid == self.pid
    }

    fn read(hwnd: HWND) -> Option<(Self, String)> {
        if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
            return None;
        }
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if thread == 0 || pid == std::process::id() {
            return None;
        }
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return None;
        }
        let _process = unsafe { OwnedHandle::from_raw_handle(raw) };
        let (mut created, mut exit, mut kernel, mut user) = unsafe {
            (
                std::mem::zeroed::<FILETIME>(),
                std::mem::zeroed(),
                std::mem::zeroed(),
                std::mem::zeroed(),
            )
        };
        if unsafe { GetProcessTimes(raw, &mut created, &mut exit, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        if unsafe { QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut length) } == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&path[..length as usize]);
        let application = Path::new(&path).file_stem()?.to_str()?.to_owned();
        Some((
            Self {
                handle: hwnd as usize,
                pid,
                thread,
                created: (u64::from(created.dwHighDateTime) << 32)
                    | u64::from(created.dwLowDateTime),
            },
            application,
        ))
    }
}

pub(super) fn windows() -> Result<Vec<(DesktopWindow, Identity)>, AppError> {
    let mut choices = Vec::new();
    for window in Window::enumerate().map_err(|_| error("无法读取已打开的窗口。"))? {
        let hwnd = window.as_raw_hwnd();
        if unsafe { IsIconic(hwnd) } != 0 {
            continue;
        }
        let title = window.title().unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        if let Some((identity, application)) = Identity::read(hwnd) {
            if [
                "logonui",
                "credentialuibroker",
                "consent",
                "lockapp",
                "taskmgr",
                "securityhealthsystray",
                "sechealthui",
                "windowsterminal",
                "cmd",
                "powershell",
                "pwsh",
                "credentialui",
                "keepass",
                "keepassxc",
                "1password",
                "bitwarden",
            ]
            .iter()
            .any(|name| application.eq_ignore_ascii_case(name))
            {
                continue;
            }
            choices.push((
                DesktopWindow {
                    id: uuid::Uuid::new_v4().to_string(),
                    title: title.chars().take(200).collect(),
                    application,
                },
                identity,
            ));
        }
        if choices.len() == 80 {
            break;
        }
    }
    Ok(choices)
}

pub(super) struct Binding {
    pub identity: Identity,
    pub window: DesktopWindow,
    token: Box<u8>,
}

impl Binding {
    pub fn bind(window: DesktopWindow, identity: Identity) -> Result<Arc<Self>, AppError> {
        if Identity::read(identity.hwnd()).map(|(id, _)| id) != Some(identity) {
            return Err(error("窗口已改变，请刷新窗口列表。"));
        }
        let target = Self {
            identity,
            window,
            token: Box::new(0),
        };
        let hwnd = target.identity.hwnd();
        if unsafe { !GetPropW(hwnd, property().1.as_ptr()).is_null() }
            || unsafe { SetPropW(hwnd, property().1.as_ptr(), target.token()) } == 0
        {
            return Err(error(
                "此窗口无法授权，可能已由另一会话使用或以管理员身份运行。",
            ));
        }
        Ok(Arc::new(target))
    }

    fn marked(&self) -> bool {
        unsafe { GetPropW(self.identity.hwnd(), property().1.as_ptr()) == self.token() }
    }

    fn token(&self) -> *mut std::ffi::c_void {
        std::ptr::from_ref(self.token.as_ref()).cast_mut().cast()
    }

    pub fn alive(&self) -> bool {
        self.marked() && self.identity.matches(self.identity.hwnd())
    }

    pub fn visible(&self) -> bool {
        let hwnd = self.identity.hwnd();
        self.alive() && unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
    }

    pub fn has_owned_dialog(&self) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GA_ROOTOWNER};
        unsafe extern "system" fn inspect(hwnd: HWND, data: isize) -> i32 {
            // EnumWindows 同步调用此回调。只有可见且归属所选窗口的独立弹窗会暂停输入。
            let (root, found) = unsafe { &mut *(data as *mut (HWND, bool)) };
            if hwnd != *root
                && unsafe { IsWindowVisible(hwnd) != 0 && GetAncestor(hwnd, GA_ROOTOWNER) == *root }
            {
                *found = true;
                return 0;
            }
            1
        }
        let mut state = (self.identity.hwnd(), false);
        unsafe { EnumWindows(Some(inspect), std::ptr::from_mut(&mut state) as isize) };
        state.1
    }

    pub fn validate(&self) -> Result<(), AppError> {
        if self.visible() {
            Ok(())
        } else {
            Err(error("目标窗口已关闭或最小化，请检查原窗口。"))
        }
    }

    pub fn focus(&self) -> Result<(), AppError> {
        if !self.alive() {
            return Err(error("目标窗口已关闭，请重新选择。"));
        }
        let hwnd = self.identity.hwnd();
        if unsafe { IsIconic(hwnd) } != 0 {
            unsafe { ShowWindowAsync(hwnd, SW_RESTORE) };
        }
        if unsafe { GetForegroundWindow() != hwnd && SetForegroundWindow(hwnd) == 0 } {
            return Err(error("请在 Windows 任务栏切到原窗口。"));
        }
        Ok(())
    }

    pub fn worker_identity(&self) -> Value {
        json!({"hwnd": self.identity.handle, "pid": self.identity.pid, "thread": self.identity.thread,
            "property": property().0, "token": self.token() as usize})
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        if self.marked() {
            unsafe { RemovePropW(self.identity.hwnd(), property().1.as_ptr()) };
        }
    }
}
