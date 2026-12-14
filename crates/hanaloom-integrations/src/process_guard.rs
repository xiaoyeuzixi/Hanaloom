#[cfg(windows)]
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};

/// 安装进程属于独立 Job；宿主退出或任务结束时，系统关闭其子进程树。
#[cfg(windows)]
pub struct ProcessGuard {
    _job: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
impl ProcessGuard {
    pub fn attach(child: &std::process::Child) -> Result<Self, hanaloom_core::AppError> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        // 句柄仅由本对象拥有；所有失败分支均关闭已经创建的 Job。
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(guard_error());
            }
            let guard = Self {
                _job: OwnedHandle::from_raw_handle(handle),
            };
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            ) == 0
                || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0
            {
                return Err(guard_error());
            }
            Ok(guard)
        }
    }

    /// 等 Windows 确认整个安装进程树退出，随后才能清理本次目录。
    pub(crate) fn settle(&self, child: &mut std::process::Child) -> bool {
        use std::os::windows::io::AsRawHandle;
        use std::time::{Duration, Instant};

        let handle = self._job.as_raw_handle();
        let active = || {
            let mut counts = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            let ok = unsafe {
                QueryInformationJobObject(
                    handle,
                    JobObjectBasicAccountingInformation,
                    (&mut counts as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    std::mem::size_of_val(&counts) as u32,
                    std::ptr::null_mut(),
                )
            };
            (ok != 0).then_some(counts.ActiveProcesses)
        };
        if active() != Some(0) && unsafe { TerminateJobObject(handle, 1) } == 0 {
            return false;
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match (active(), child.try_wait()) {
                (Some(0), Ok(Some(_))) => return true,
                (None, _) | (_, Err(_)) => return false,
                _ if Instant::now() >= deadline => return false,
                _ => std::thread::sleep(Duration::from_millis(25)),
            };
        }
    }
}

#[cfg(windows)]
fn guard_error() -> hanaloom_core::AppError {
    hanaloom_core::AppError::new(
        "process_guard",
        "无法建立 Windows 进程保护，此次工具操作已停止。",
    )
}

#[cfg(not(windows))]
pub struct ProcessGuard;
#[cfg(not(windows))]
impl ProcessGuard {
    pub fn attach(_: &std::process::Child) -> Result<Self, hanaloom_core::AppError> {
        Ok(Self)
    }

    pub(crate) fn settle(&self, child: &mut std::process::Child) -> bool {
        if child.try_wait().is_ok_and(|status| status.is_some()) {
            return true;
        }
        let _ = child.kill();
        child.wait().is_ok()
    }
}
