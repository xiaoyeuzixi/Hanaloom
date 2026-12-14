//! Windows 受限 CLI 的标准输入输出。与桌面共用二进制，不再借用另一个 Agent。
use hanaloom_core::AppError;
use std::{
    os::windows::ffi::OsStrExt,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0},
    Security::{
        CreateRestrictedToken, CreateWellKnownSid, SID_AND_ATTRIBUTES, SetTokenInformation,
        TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel, WinLowLabelSid,
    },
    System::{
        Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        Environment::GetCommandLineW,
        Threading::{
            CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess,
            INFINITE, OpenProcessToken, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
            WaitForSingleObject,
        },
    },
};

mod view;
pub(crate) use view::Workspace;

const ENTRY: &str = "--hanaloom-workspace";

fn failed() -> AppError {
    AppError::new(
        "workspace_sandbox",
        "无法启动本轮 Windows 工作环境。请检查项目和临时目录权限。",
    )
}

/// 仅初始化 Hanaloom 刚刚创建的空缓存。绝不对原项目、用户目录或系统目录修改完整性标签。
pub(crate) fn initialize_cache(profile: &Path) -> Result<(), AppError> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::CreateDirectoryW,
    };
    let path: Vec<_> = profile.as_os_str().encode_wide().chain([0]).collect();
    let label: Vec<_> = "S:(ML;OICI;NW;;;LW)".encode_utf16().chain([0]).collect();
    let mut descriptor = null_mut();
    // 创建时赋予可继承的低完整性标签。原始用户权限和系统安全策略保持不变。
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            label.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(failed());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let created = CreateDirectoryW(path.as_ptr(), &attributes);
        LocalFree(descriptor);
        if created == 0 {
            return Err(failed());
        }
    }
    Ok(())
}

pub(crate) fn wrap(inner: &Command) -> Result<Command, AppError> {
    let mut host = Command::new(std::env::current_exe().map_err(|_| failed())?);
    for (name, value) in inner.get_envs() {
        match value {
            Some(value) => host.env(name, value),
            None => host.env_remove(name),
        };
    }
    host.arg(ENTRY)
        .arg(inner.get_program())
        .args(inner.get_args())
        .current_dir(inner.get_current_dir().ok_or_else(failed)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    Ok(host)
}

/// 在窗口初始化前处理内部命令。此入口只允许以降低后的进程权限执行。
pub fn run_if_requested() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(ENTRY)) {
        std::process::exit(run().unwrap_or_else(|()| {
            eprintln!("hanaloom_workspace_start_failed");
            125
        }));
    }
}

fn token() -> Result<OwnedHandle, ()> {
    let mut handle = null_mut();
    // 只降低子进程的权限。低完整性进程仍可以创建自己的命令管道，常规项目文件保持原标签。
    unsafe {
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT,
            &mut handle,
        ) == 0
        {
            return Err(());
        }
        let base = OwnedHandle::from_raw_handle(handle);
        const DISABLE_MAX_PRIVILEGE: u32 = 1;
        const LUA_TOKEN: u32 = 4;
        if CreateRestrictedToken(
            base.as_raw_handle(),
            DISABLE_MAX_PRIVILEGE | LUA_TOKEN,
            0,
            null(),
            0,
            null(),
            0,
            null(),
            &mut handle,
        ) == 0
        {
            return Err(());
        }
        let token = OwnedHandle::from_raw_handle(handle);
        let mut sid = [0_u32; 20];
        let mut n = size_of_val(&sid) as u32;
        if CreateWellKnownSid(WinLowLabelSid, null_mut(), sid.as_mut_ptr().cast(), &mut n) == 0 {
            return Err(());
        }
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid.as_mut_ptr().cast(),
                Attributes: windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY as u32,
            },
        };
        if SetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            (&label as *const TOKEN_MANDATORY_LABEL).cast(),
            size_of_val(&label) as u32 + n,
        ) == 0
        {
            return Err(());
        }
        Ok(token)
    }
}

fn run() -> Result<i32, ()> {
    let program = std::env::args_os().nth(2).ok_or(())?;
    if !Path::new(&program).is_absolute() {
        return Err(());
    }
    let program: Vec<_> = program.encode_wide().chain([0]).collect();
    let token = token()?;
    // 独立入口在桌面初始化前执行。原样转交父进程已转义的参数、环境和三个管道，
    // 避免转码、二次解析以及 GUI 进程启动终端时的控制台闪现。
    unsafe {
        let raw = GetCommandLineW();
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let command = std::slice::from_raw_parts(raw, len + 1);
        let mut line = cli_arguments(command).ok_or(())?.to_owned();
        let info = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: GetStdHandle(STD_INPUT_HANDLE),
            hStdOutput: GetStdHandle(STD_OUTPUT_HANDLE),
            hStdError: GetStdHandle(STD_ERROR_HANDLE),
            ..Default::default()
        };
        for pipe in [info.hStdInput, info.hStdOutput, info.hStdError] {
            if SetHandleInformation(pipe, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) == 0 {
                return Err(());
            }
        }
        let mut child = PROCESS_INFORMATION::default();
        if CreateProcessAsUserW(
            token.as_raw_handle(),
            program.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW,
            null(),
            null(),
            &info,
            &mut child,
        ) == 0
        {
            return Err(());
        }
        let process = OwnedHandle::from_raw_handle(child.hProcess);
        drop(OwnedHandle::from_raw_handle(child.hThread));
        let mut code = 0;
        if WaitForSingleObject(process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0
            || GetExitCodeProcess(process.as_raw_handle(), &mut code) == 0
        {
            return Err(());
        }
        Ok(code as i32)
    }
}

/// 只跳过宿主程序路径和固定开关。目标 CLI 的参数保留 Rust 原有的 Windows 引号规则。
fn cli_arguments(raw: &[u16]) -> Option<&[u16]> {
    let mut rest = raw;
    for _ in 0..2 {
        let mut quoted = false;
        let end = rest.iter().position(|&c| {
            if c == 34 {
                quoted = !quoted;
            }
            !quoted && matches!(c, 9 | 32)
        })?;
        rest = &rest[end..];
        rest = &rest[rest.iter().position(|&c| !matches!(c, 9 | 32))?..];
    }
    (rest.len() > 1).then_some(rest)
}
