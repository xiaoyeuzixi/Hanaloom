use std::{collections::HashSet, env, path::PathBuf};

// 资源管理器和已经启动的桌面进程可能仍持有安装前的 PATH。只补充搜索目录，
// 不改系统环境，也不把项目工作目录或空 PATH 项当成可执行程序来源。
pub(super) fn system_dirs() -> Vec<PathBuf> {
    let mut dirs = process_dirs();
    supplement(&mut dirs);
    absolute_unique(dirs)
}

fn process_dirs() -> Vec<PathBuf> {
    env::var_os("PATH")
        .iter()
        .flat_map(env::split_paths)
        .collect()
}

#[cfg(not(windows))]
fn supplement(_: &mut Vec<PathBuf>) {}

#[cfg(windows)]
fn supplement(dirs: &mut Vec<PathBuf>) {
    for path in windows_path() {
        dirs.extend(env::split_paths(&path));
    }
    for (variable, suffix) in [
        ("NVM_SYMLINK", ""),
        ("ProgramFiles", "nodejs"),
        ("LOCALAPPDATA", "Programs/nodejs"),
        ("LOCALAPPDATA", "Volta/bin"),
    ] {
        if let Some(base) = env::var_os(variable) {
            dirs.push(PathBuf::from(base).join(suffix));
        }
    }
}

pub(crate) fn system_search_paths() -> Vec<PathBuf> {
    let mut dirs = process_dirs();
    for (variable, suffix) in [
        ("NPM_CONFIG_PREFIX", ""),
        ("APPDATA", "npm"),
        ("LOCALAPPDATA", "Yarn/Data/global"),
        ("LOCALAPPDATA", "Microsoft/WinGet/Links"),
        ("BUN_INSTALL", "install/global"),
    ] {
        if let Some(base) = env::var_os(variable) {
            dirs.push(PathBuf::from(base).join(suffix));
        }
    }
    if let Ok(home) = crate::native::user_home() {
        for suffix in [
            ".local/bin",
            ".kimi-code/bin",
            ".bun/bin",
            ".bun/install/global",
            ".npm-global",
            "AppData/Roaming/npm",
        ] {
            dirs.push(home.join(suffix));
        }
    }
    supplement(&mut dirs);
    package_dirs(dirs)
}

fn package_dirs(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for dir in dirs {
        // 对 node_modules/.bin 只回到它所属的包根，绝不解释 cmd 或 ps1 的内容。
        if dir.ends_with("node_modules/.bin")
            && let Some(base) = dir.ancestors().nth(2)
        {
            roots.push(base.to_path_buf());
        }
        roots.push(dir);
    }
    absolute_unique(roots)
}

fn absolute_unique(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    dirs.into_iter()
        .filter(|dir| {
            dir.is_absolute() && {
                let mut key = dir.components().collect::<PathBuf>().into_os_string();
                if cfg!(windows) {
                    key.make_ascii_lowercase();
                }
                seen.insert(key)
            }
        })
        .collect()
}

#[cfg(windows)]
fn windows_path() -> impl Iterator<Item = std::ffi::OsString> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::core::w;
    [
        (HKEY_CURRENT_USER, w!("Environment")),
        (
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
        ),
    ]
    .into_iter()
    .filter_map(|(key, subkey)| {
        // RegGetValueW 展开 REG_EXPAND_SZ；容量按 Windows 环境变量上限计算，长度以字节计。
        let mut buffer = vec![0u16; 32768];
        let mut bytes = (buffer.len() * 2) as u32;
        let result = unsafe {
            RegGetValueW(
                key,
                subkey,
                w!("Path"),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let value = buffer.get(..bytes as usize / 2)?;
        (result == 0).then(|| OsString::from_wide(value.strip_suffix(&[0]).unwrap_or(value)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_bin_dirs_expand_to_package_roots_and_keep_path_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("本地 工具");
        let bin = root.join("node_modules/.bin");
        let other = tmp.path().join("other/bin");
        assert_eq!(
            package_dirs(vec![
                "".into(),
                ".".into(),
                bin.clone(),
                other.clone(),
                root.clone()
            ]),
            [root, bin, other]
        );
    }
}
