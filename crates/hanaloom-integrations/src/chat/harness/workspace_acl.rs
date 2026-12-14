use hanaloom_core::AppError;
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, ErrorKind},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, Prefix},
    ptr::{null, null_mut},
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, GENERIC_ALL, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, AddAccessAllowedAceEx, AddAce,
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo},
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetLengthSid, GetTokenInformation,
        INHERITED_ACE, InitializeAcl, OWNER_SECURITY_INFORMATION, PSID, SECURITY_MAX_SID_SIZE,
        TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
    },
    System::{
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, MAXIMUM_ALLOWED},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

const ACL_ACCESS: u32 = READ_CONTROL | WRITE_DAC;
static REPAIR: Mutex<()> = Mutex::new(());

pub(super) fn prepare(root: &Path, temp: &Path) -> Result<(), AppError> {
    let root_real = root.canonicalize().map_err(|_| unavailable())?;
    let temp_real = temp.canonicalize().map_err(|_| unavailable())?;
    if root_real.parent().is_none() || temp_real.starts_with(&root_real) {
        return Err(AppError::new(
            "harness_workspace_scope",
            "请选择独立的项目子文件夹。Harness 的工作区需要与其临时目录分开。",
        ));
    }
    // Harness 每轮都会在这里再创建 dsh-* 子目录。只为私有临时目录准备可继承的所有者权限。
    let temporary =
        open_directory(temp, ACL_ACCESS | MAXIMUM_ALLOWED).map_err(|_| unavailable())?;
    add_owner_right(
        &temporary,
        windows_sys::Win32::Security::CONTAINER_INHERIT_ACE,
    )?;
    let needs_repair = || match open_directory(root, ACL_ACCESS | WRITE_OWNER) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Ok(true),
        Err(_) => Err(unavailable()),
    };
    if !needs_repair()? {
        return Ok(());
    }
    if !matches!(
        root_real.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) {
        return Err(unavailable());
    }

    // 首次打开同一目录的多个会话共用一次 ACL 修复。
    let _guard = REPAIR.lock().map_err(|_| unavailable())?;
    if needs_repair()? {
        // Windows 对以 MAXIMUM_ALLOWED 打开的句柄只更新当前 ACL，不重新传播继承条目。
        let directory =
            open_directory(root, ACL_ACCESS | MAXIMUM_ALLOWED).map_err(|_| unavailable())?;
        add_owner_right(&directory, 0)?;
        open_directory(root, ACL_ACCESS | WRITE_OWNER).map_err(|_| unavailable())?;
    }
    Ok(())
}

fn unavailable() -> AppError {
    AppError::new(
        "harness_workspace_acl",
        "DeepSeek Harness 无法初始化 Windows 工作区权限。请选择当前账号拥有且能更改权限的本地项目文件夹。",
    )
}

fn open_directory(path: &Path, access: u32) -> io::Result<File> {
    let directory = OpenOptions::new()
        .access_mode(access | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = directory.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::from(ErrorKind::InvalidInput));
    }
    Ok(directory)
}

struct Descriptor(*mut c_void);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // 此缓冲区由 GetSecurityInfo 分配，owner 和 DACL 借用它。
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}

#[repr(C)]
struct TokenUserBuffer {
    user: TOKEN_USER,
    sid: [u8; SECURITY_MAX_SID_SIZE as usize],
}

fn add_owner_right(directory: &File, inheritance: u32) -> Result<(), AppError> {
    let mut token = null_mut();
    let mut owner = null_mut();
    let mut acl = null_mut();
    let mut descriptor = Descriptor(null_mut());
    let mut user = std::mem::MaybeUninit::<TokenUserBuffer>::uninit();
    let mut length = 0;
    let handle = directory.as_raw_handle();

    // 只给目录的现有所有者补根目录上的 WRITE_OWNER。Harness 仍自行建立受限令牌与工作区写入范围。
    // 所有指针来自存活的句柄、描述符或对齐缓冲区，Win32 调用失败时保留原拒绝。
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(unavailable());
        }
        let token = OwnedHandle::from_raw_handle(token);
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of::<TokenUserBuffer>() as u32,
            &mut length,
        ) == 0
            || GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor.0,
            ) != ERROR_SUCCESS
            || owner.is_null()
            || acl.is_null()
            || EqualSid(owner, (*user.as_ptr()).user.User.Sid) == 0
        {
            return Err(unavailable());
        }

        let new_acl = with_owner_right(&*acl, owner, inheritance)?;
        if SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_acl.as_ptr().cast(),
            null(),
        ) != ERROR_SUCCESS
        {
            return Err(unavailable());
        }
    }
    Ok(())
}

/// 调用方在构造期间持有原 ACL 和所有者 SID 的有效安全描述符。
unsafe fn with_owner_right(acl: &ACL, owner: PSID, inheritance: u32) -> Result<Vec<u32>, AppError> {
    unsafe {
        let revision = u32::from(acl.AclRevision);
        let size =
            u32::from(acl.AclSize) + size_of::<ACCESS_ALLOWED_ACE>() as u32 + GetLengthSid(owner);
        let mut buffer = vec![0_u32; size.div_ceil(4) as usize];
        let new_acl: *mut ACL = buffer.as_mut_ptr().cast();
        if InitializeAcl(new_acl, size, revision) == 0 {
            return Err(unavailable());
        }
        let mut inserted = false;
        let count = u32::from(acl.AceCount);
        for index in 0..=count {
            let mut entry = null_mut();
            if index < count && GetAce(acl, index, &mut entry) == 0 {
                return Err(unavailable());
            }
            let header = entry.cast::<ACE_HEADER>().as_ref();
            if !inserted && header.is_none_or(|ace| u32::from(ace.AceFlags) & INHERITED_ACE != 0) {
                // 项目根不向下继承，私有缓存只向子目录继承。
                if AddAccessAllowedAceEx(new_acl, revision, inheritance, WRITE_OWNER, owner) == 0 {
                    return Err(unavailable());
                }
                inserted = true;
            }
            let Some(header) = header else { break };
            match u32::from(header.AceType) {
                ACCESS_ALLOWED_ACE_TYPE => {}
                ACCESS_DENIED_ACE_TYPE
                    if (*entry.cast::<ACCESS_DENIED_ACE>()).Mask & (WRITE_OWNER | GENERIC_ALL)
                        == 0 => {}
                // 显式或继承的拒绝以及受策略管理的条目交由目录管理员处理。
                _ => return Err(unavailable()),
            }
            if AddAce(
                new_acl,
                revision,
                u32::MAX,
                entry,
                u32::from(header.AceSize),
            ) == 0
            {
                return Err(unavailable());
            }
        }
        Ok(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    };

    fn with_descriptor(sddl: &str, check: impl FnOnce(&ACL, PSID)) {
        let text: Vec<_> = sddl.encode_utf16().chain([0]).collect();
        let mut descriptor = Descriptor(null_mut());
        let mut acl = null_mut();
        let mut owner = null_mut();
        let mut present = 0;
        let mut defaulted = 0;
        // 测试仅构造内存中的 ACL，拒绝条目与继承条目都由 Windows 解析。
        unsafe {
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    1,
                    &mut descriptor.0,
                    null_mut(),
                ),
                0
            );
            assert_ne!(
                GetSecurityDescriptorOwner(descriptor.0, &mut owner, &mut defaulted),
                0
            );
            assert_ne!(
                GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut acl, &mut defaulted),
                0
            );
            assert!(present != 0 && !acl.is_null() && !owner.is_null());
            check(&*acl, owner);
        }
    }

    #[test]
    fn adds_only_a_non_inheriting_owner_entry_and_preserves_denials() {
        with_descriptor(
            "O:SYD:(A;OICI;GRGW;;;SY)(A;ID;GR;;;AU)",
            |original, owner| unsafe {
                let patched = with_owner_right(original, owner, 0).unwrap();
                let updated: *const ACL = patched.as_ptr().cast();
                assert_eq!((*updated).AceCount, original.AceCount + 1);
                let mut entry = null_mut();
                assert_ne!(GetAce(updated, 1, &mut entry), 0);
                let entry = &*entry.cast::<ACCESS_ALLOWED_ACE>();
                assert_eq!(entry.Header.AceFlags, 0);
                assert_eq!(entry.Mask, WRITE_OWNER);
                assert_ne!(
                    EqualSid(owner, (&raw const entry.SidStart).cast_mut().cast()),
                    0
                );

                for (previous, next) in [(0, 0), (1, 2)] {
                    let ace_bytes = |acl: *const ACL, index| {
                        let mut entry = null_mut();
                        assert_ne!(GetAce(acl, index, &mut entry), 0);
                        let size = usize::from((*entry.cast::<ACE_HEADER>()).AceSize);
                        std::slice::from_raw_parts(entry.cast::<u8>(), size).to_vec()
                    };
                    assert_eq!(ace_bytes(original, previous), ace_bytes(updated, next));
                }
            },
        );
        for flags in ["", "ID"] {
            with_descriptor(&format!("O:SYD:(D;{flags};WO;;;SY)"), |acl, owner| {
                assert!(unsafe { with_owner_right(acl, owner, 0) }.is_err());
            });
        }
    }
}
