//! 外部桥只负责传输。命名管道限定当前 Windows 用户，收发双方不共享应用状态副本。
use super::operations;
use crate::lifecycle::BackgroundIdle;
use hanaloom_core::AppError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    ffi::OsString,
    io,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tauri::Manager;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions},
    sync::{Mutex, Semaphore},
    time::timeout,
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_BUSY, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    System::{
        Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};

pub(super) const REQUEST_LIMIT: usize =
    4 * hanaloom_core::TURN_IMAGE_BYTES.div_ceil(3) + 192 * 1024;
const RESPONSE_LIMIT: usize = 4 * hanaloom_core::IMAGE_BYTES.div_ceil(3) + 256 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(15);
const HANDLER_TIMEOUT: Duration = Duration::from_secs(55);
const REQUEST_SLOTS: u32 = 32;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub name: String,
    pub args: Value,
}

fn user_sid() -> io::Result<String> {
    #[repr(C)]
    struct UserInfo {
        user: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    // Windows 将 SID 存放在调用方分配的缓冲区中，转换后的字符串由 LocalFree 释放。
    unsafe {
        let mut handle = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(handle);
        let mut info = std::mem::MaybeUninit::<UserInfo>::uninit();
        let mut bytes = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            info.as_mut_ptr().cast(),
            std::mem::size_of::<UserInfo>() as u32,
            &mut bytes,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut text = std::ptr::null_mut();
        if ConvertSidToStringSidW((*info.as_ptr()).user.User.Sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(sid)
    }
}

fn address(identifier: &str, sid: &str) -> String {
    format!(r"\\.\pipe\hanaloom-v2-{identifier}-{sid}")
}

fn create(sid: &str, address: &str, first: bool) -> io::Result<NamedPipeServer> {
    let descriptor: Vec<_> = format!("D:P(A;;GA;;;{sid})")
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe {
        let mut security = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            descriptor.as_ptr(),
            SDDL_REVISION_1,
            &mut security,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                address,
                std::ptr::from_mut(&mut attributes).cast(),
            );
        LocalFree(security);
        result
    }
}

pub(super) fn listen(app: tauri::AppHandle) -> io::Result<()> {
    let sid = user_sid()?;
    let address = address(&app.config().identifier, &sid);
    let mut listener = tauri::async_runtime::block_on(async { create(&sid, &address, true) })?;
    let slots = Arc::new(Semaphore::new(REQUEST_SLOTS as usize));
    if let Some(idle) = app.try_state::<Arc<BackgroundIdle>>() {
        idle.inner()
            .clone()
            .watch(app.clone(), slots.clone(), REQUEST_SLOTS);
    }
    tauri::async_runtime::spawn(async move {
        loop {
            let connected = listener.connect().await;
            // 先准备接收下一次连接的实例，避免在交接时丢失管道所有权。
            let next = loop {
                if let Ok(next) = create(&sid, &address, false) {
                    break next;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            };
            let mut client = std::mem::replace(&mut listener, next);
            if connected.is_err() {
                continue;
            }
            let Ok(permit) = slots.clone().acquire_owned().await else {
                break;
            };
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _permit = permit;
                let _ = serve(&app, &mut client).await;
            });
        }
    });
    Ok(())
}

async fn serve(app: &tauri::AppHandle, client: &mut NamedPipeServer) -> io::Result<()> {
    let request = timeout(IO_TIMEOUT, read_frame(client, REQUEST_LIMIT)).await??;
    let mut pid = 0;
    let observed = unsafe { GetNamedPipeClientProcessId(client.as_raw_handle(), &mut pid) };
    let pid = (observed != 0).then_some(pid);
    if let Some(idle) = app.try_state::<Arc<BackgroundIdle>>() {
        idle.connected(pid);
    }
    let result = timeout(HANDLER_TIMEOUT, operations::respond(app, request, pid))
        .await
        .unwrap_or_else(|_| Err(timed_out()));
    timeout(IO_TIMEOUT, write_frame(client, &result, RESPONSE_LIMIT)).await?
}

async fn read_frame<T: serde::de::DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> io::Result<T> {
    let len = stream.read_u32().await? as usize;
    if len > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

async fn write_frame(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
    limit: usize,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await
}

fn verify_server(pipe: &NamedPipeClient) -> io::Result<()> {
    let mut pid = 0;
    let mut path = vec![0_u16; 32768];
    let mut len = path.len() as u32;
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedHandle::from_raw_handle(handle);
        if QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    if std::fs::canonicalize(OsString::from_wide(&path[..len as usize]))?
        != std::fs::canonicalize(std::env::current_exe()?)?
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn timed_out() -> AppError {
    AppError::new("mcp_timeout", "请求超时，请先刷新状态并核对操作结果。")
}
fn unavailable() -> AppError {
    AppError::new(
        "mcp_unavailable",
        "无法连接 Hanaloom，请确认桌面程序和外部访问设置。",
    )
}

pub(super) struct Client {
    address: String,
    database: Option<PathBuf>,
    connected: Mutex<bool>,
}

impl Client {
    pub(super) fn new(config: &tauri::utils::config::Config) -> io::Result<Self> {
        Ok(Self {
            address: address(&config.identifier, &user_sid()?),
            database: super::local_database(config),
            connected: Mutex::new(false),
        })
    }
    async fn open(&self, show: bool) -> Result<NamedPipeClient, AppError> {
        let mut connected = self.connected.lock().await;
        let mut launched = false;
        loop {
            match ClientOptions::new().open(&self.address) {
                Ok(pipe) => {
                    verify_server(&pipe).map_err(|_| unavailable())?;
                    *connected = true;
                    return Ok(pipe);
                }
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound && (!*connected || show) => {
                    if !launched {
                        let db = self.database.clone().ok_or_else(unavailable)?;
                        tokio::task::spawn_blocking(move || {
                            hanaloom_core::Store::check_external_mcp_start(&db, show)?;
                            let mut process = std::process::Command::new(
                                std::env::current_exe().map_err(|_| unavailable())?,
                            );
                            if !show {
                                process.arg(super::BACKGROUND_ARG);
                            }
                            use std::process::Stdio;
                            process
                                .stdin(Stdio::null())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .spawn()
                                .map(|_| ())
                                .map_err(|_| unavailable())
                        })
                        .await
                        .map_err(|_| unavailable())??;
                        launched = true;
                    }
                }
                Err(_) => return Err(unavailable()),
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    pub(super) async fn call(&self, name: &str, args: Value) -> Result<Value, AppError> {
        let mut pipe = timeout(IO_TIMEOUT, self.open(name == "hanaloom_show_window"))
            .await
            .map_err(|_| timed_out())??;
        let request = Request {
            name: name.into(),
            args,
        };
        timeout(IO_TIMEOUT, write_frame(&mut pipe, &request, REQUEST_LIMIT))
            .await
            .map_err(|_| timed_out())?
            .map_err(|_| unavailable())?;
        timeout(
            HANDLER_TIMEOUT + IO_TIMEOUT,
            read_frame(&mut pipe, RESPONSE_LIMIT),
        )
        .await
        .map_err(|_| timed_out())?
        .map_err(|_| unavailable())?
    }
}
