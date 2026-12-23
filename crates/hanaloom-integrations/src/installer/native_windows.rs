//! 原生 CLI 没有 npm 清单。只读取文件版本资源，不启动 PATH 中的同名程序。
use hanaloom_core::ToolInstallation;
use std::{os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

const TRANSLATIONS: &str = r"\VarFileInfo\Translation";

pub(super) fn inspect(root: &Path, runtime: &str) -> Option<ToolInstallation> {
    let (name, product, company) = match runtime {
        "claudeCode" => ("claude.exe", "Claude Code", "Anthropic PBC"),
        "copilotCli" => ("copilot.exe", "GitHub Copilot CLI", "GitHub Inc."),
        _ => return None,
    };
    let entry = root.join(name);
    if !entry.is_absolute() || !entry.is_file() {
        return None;
    }
    let version = read_version(&entry, product, company)?;
    hanaloom_core::adapter_accepts_version(runtime, &version).then(|| ToolInstallation {
        runtime_id: runtime.into(),
        version,
        root: root.to_string_lossy().into_owned(),
        entry: entry.to_string_lossy().into_owned(),
        node_based: false,
    })
}

fn read_version(entry: &Path, product: &str, company: &str) -> Option<String> {
    let path: Vec<_> = entry.as_os_str().encode_wide().chain([0]).collect();
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
    if size == 0 || size > 1024 * 1024 {
        return None;
    }
    let mut block = vec![0u16; (size as usize).div_ceil(2)];
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    query(&block, TRANSLATIONS)?
        .as_chunks::<2>()
        .0
        .iter()
        .find_map(|pair| {
            let table = format!(r"\StringFileInfo\{:04x}{:04x}", pair[0], pair[1]);
            let read = |key: &str| {
                let value = query(&block, &format!(r"{table}\{key}"))?;
                String::from_utf16(value.strip_suffix(&[0]).unwrap_or(value)).ok()
            };
            if read("ProductName")? != product || read("CompanyName")? != company {
                return None;
            }
            semantic_version(&read("ProductVersion").or_else(|| read("FileVersion"))?)
        })
}

fn query<'a>(block: &'a [u16], key: &str) -> Option<&'a [u16]> {
    let name: Vec<_> = key.encode_utf16().chain([0]).collect();
    let mut value = null_mut();
    let mut len = 0;
    if unsafe { VerQueryValueW(block.as_ptr().cast(), name.as_ptr(), &mut value, &mut len) } == 0 {
        return None;
    }
    // 返回值指向原缓冲区。翻译表长度以字节计，字符串长度以 UTF-16 单元计。
    let offset = (value as usize).checked_sub(block.as_ptr() as usize)?;
    if !offset.is_multiple_of(2) {
        return None;
    }
    let start = offset / 2;
    let units = if key == TRANSLATIONS { len / 2 } else { len };
    block.get(start..start.checked_add(units as usize)?)
}

fn semantic_version(value: &str) -> Option<String> {
    // Windows 资源常在三段版本后补零。非零修订号不能直接丢弃。
    let value = value.trim();
    let version = semver::Version::parse(value)
        .ok()
        .or_else(|| semver::Version::parse(value.strip_suffix(".0")?).ok())?;
    Some(version.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_versions_only_drop_a_zero_revision() {
        for (raw, expected) in [
            ("2.1.337.0", "2.1.337"),
            ("1.0.114", "1.0.114"),
            ("1.2.3-beta.0", "1.2.3-beta.0"),
        ] {
            assert_eq!(semantic_version(raw).as_deref(), Some(expected));
        }
        for raw in ["unknown", "1.2", "2.1.337.4"] {
            assert!(semantic_version(raw).is_none());
        }
    }

    #[test]
    fn matching_executable_name_alone_is_not_an_installation() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("claude.exe"), b"MZ").unwrap();
        assert!(inspect(root.path(), "claudeCode").is_none());
    }
}
