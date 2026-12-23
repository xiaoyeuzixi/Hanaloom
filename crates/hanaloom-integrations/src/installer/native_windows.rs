//! 原生 CLI 没有 npm 清单。只读取文件资源，不启动 PATH 中的同名程序。
use hanaloom_core::ToolInstallation;
use std::{os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
    System::LibraryLoader::{
        FindResourceW, LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        LoadLibraryExW, LoadResource, LockResource, SizeofResource,
    },
};

const TRANSLATIONS: &str = r"\VarFileInfo\Translation";

pub(super) fn inspect(root: &Path, runtime: &str) -> Option<ToolInstallation> {
    let (name, version): (&str, fn(&Path) -> Option<String>) = match runtime {
        "claudeCode" => ("claude.exe", |p| {
            read_version(p, "Claude Code", "Anthropic PBC")
        }),
        "copilotCli" => ("copilot.exe", |p| {
            read_version(p, "GitHub Copilot CLI", "GitHub Inc.")
        }),
        "kimiCode" => ("kimi.exe", kimi_version),
        _ => return None,
    };
    let entry = root.join(name);
    if !entry.is_absolute() || !entry.is_file() {
        return None;
    }
    let version = version(&entry)?;
    hanaloom_core::adapter_accepts_version(runtime, &version).then(|| ToolInstallation {
        runtime_id: runtime.into(),
        version,
        root: root.to_string_lossy().into_owned(),
        entry: entry.to_string_lossy().into_owned(),
        node_based: false,
    })
}

pub(super) fn node_version(entry: &Path) -> Option<String> {
    read_version(entry, "Node.js", "Node.js")
}

struct ResourceModule(HMODULE);

impl Drop for ResourceModule {
    fn drop(&mut self) {
        // 只持有一次成功的数据映射，资源指针不离开映射的生命周期。
        unsafe { FreeLibrary(self.0) };
    }
}

fn kimi_version(entry: &Path) -> Option<String> {
    // 独立版的 PE 版本属于内嵌的 Node.js，Kimi 自身版本在单文件发行资源中。
    node_version(entry)?;
    let path: Vec<_> = entry.as_os_str().encode_wide().chain([0]).collect();
    let flags = LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE | LOAD_LIBRARY_AS_IMAGE_RESOURCE;
    // 只映射资源，不加载依赖、不执行入口。RT_RCDATA 为 Win32 整数资源类型 10。
    let module = unsafe { LoadLibraryExW(path.as_ptr(), null_mut(), flags) };
    if module.is_null() {
        return None;
    }
    let module = ResourceModule(module);
    let resource = unsafe {
        FindResourceW(
            module.0,
            windows_sys::core::w!("NODE_SEA_BLOB"),
            std::ptr::without_provenance(10),
        )
    };
    if resource.is_null() {
        return None;
    }
    let size = unsafe { SizeofResource(module.0, resource) } as usize;
    let data = unsafe { LoadResource(module.0, resource) };
    if data.is_null() || size == 0 {
        return None;
    }
    let bytes = unsafe { LockResource(data) };
    if bytes.is_null() {
        return None;
    }
    // LockResource 返回的指针在模块释放前有效。只检查资源开头，避免扫描整个发行包。
    let head = unsafe { std::slice::from_raw_parts(bytes.cast::<u8>(), size.min(64 * 1024)) };
    kimi_build_version(head)
}

fn kimi_build_version(head: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(head);
    let (_, body) = text.split_once("KIMI_BUILD_INFO = {")?;
    let (fields, _) = body.split_once('}')?;
    let field = |key: &str| {
        fields.split(',').find_map(|field| {
            let (name, value) = field.split_once(':')?;
            if name.trim() != key {
                return None;
            }
            value
                .trim()
                .strip_prefix("optionalBuildString(\"")?
                .strip_suffix("\")")
        })
    };
    if field("buildTarget")? != "win32-x64" {
        return None;
    }
    semver::Version::parse(field("version")?)
        .ok()
        .map(|v| v.to_string())
}

fn read_version(entry: &Path, product: &str, company: &str) -> Option<String> {
    if !entry.is_absolute() {
        return None;
    }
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
        for (file, runtime) in [("claude.exe", "claudeCode"), ("kimi.exe", "kimiCode")] {
            std::fs::write(root.path().join(file), b"MZ").unwrap();
            assert!(inspect(root.path(), runtime).is_none());
        }
    }

    #[test]
    fn kimi_needs_its_own_version_and_windows_target_in_the_same_build() {
        let sample = r#"KIMI_BUILD_INFO = {
            version: optionalBuildString("2.10.1"),
            channel: optionalBuildString(""),
            buildTarget: optionalBuildString("win32-x64")
        };"#;
        assert_eq!(
            kimi_build_version(sample.as_bytes()).as_deref(),
            Some("2.10.1")
        );
        for invalid in [
            sample.replace("KIMI_BUILD_INFO", "BUILD_INFO"),
            sample.replace("2.10.1", "unknown"),
            sample.replace("win32-x64", "linux-x64"),
            sample.replace("channel:", "}; other = { channel:"),
            sample.replace("version:", "otherVersion:"),
        ] {
            assert!(kimi_build_version(invalid.as_bytes()).is_none());
        }
        assert!(kimi_build_version(b"Node.js 24.15.0 kimi-code 0.20.1").is_none());
    }
}
