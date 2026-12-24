use std::{
    collections::HashSet,
    env,
    path::{Path, PathBuf},
};
#[cfg(windows)]
use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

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

#[cfg(target_os = "macos")]
fn supplement(dirs: &mut Vec<PathBuf>) {
    // Finder 启动的应用不读取交互式 shell 配置。
    for prefix in ["/opt/homebrew", "/usr/local"] {
        dirs.push(Path::new(prefix).join("bin"));
        dirs.push(Path::new(prefix).join("opt/node@24/bin"));
    }
    if let Ok(home) = crate::native::user_home() {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".volta/bin"));
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn supplement(_: &mut Vec<PathBuf>) {}

#[cfg(windows)]
fn supplement(dirs: &mut Vec<PathBuf>) {
    for path in registered_env("Path") {
        dirs.extend(env::split_paths(&path));
    }
    dirs.extend(registered_env("NVM_SYMLINK").map(PathBuf::from));
    dirs.extend(registered_paths(r"SOFTWARE\Node.js", "InstallPath"));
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
    dirs.extend(env::var_os("NPM_CONFIG_PREFIX").map(PathBuf::from));
    #[cfg(windows)]
    dirs.extend(registered_env("NPM_CONFIG_PREFIX").map(PathBuf::from));
    if let Ok(home) = crate::native::user_home() {
        let config = env::var_os("NPM_CONFIG_USERCONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".npmrc"));
        dirs.extend(npm_prefix(&config, &home));
    }
    for (variable, suffix) in [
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

// 只读取用户级配置的 prefix，忽略项目配置、脚本和其他字段。路径不经过 shell。
fn npm_prefix(config: &Path, home: &Path) -> Option<PathBuf> {
    use std::io::{BufRead, BufReader, Read};

    const LIMIT: u64 = 128 * 1024;
    if !config.is_absolute() || !config.is_file() {
        return None;
    }
    let file = std::fs::File::open(config).ok()?;
    if file.metadata().ok()?.len() > LIMIT {
        return None;
    }
    let mut prefix = None;
    for line in BufReader::new(file.take(LIMIT)).lines() {
        let line = line.ok()?;
        let Some((key, value)) = line.trim_start_matches('\u{feff}').split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("prefix") {
            let value = Path::new(value.trim().trim_matches(['"', '\'']));
            let root = ["~", "${HOME}", "${USERPROFILE}", "%USERPROFILE%"]
                .iter()
                .find_map(|base| value.strip_prefix(base).ok())
                .map_or_else(|| value.to_owned(), |tail| home.join(tail));
            prefix = root.is_absolute().then_some(root);
        }
    }
    prefix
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
        #[cfg(target_os = "macos")]
        if dir.ends_with("bin")
            && let Some(prefix) = dir.parent()
        {
            roots.push(prefix.join("lib"));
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
fn registered_env(name: &str) -> impl Iterator<Item = std::ffi::OsString> {
    [
        (HKEY_CURRENT_USER, "Environment"),
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
    ]
    .into_iter()
    .filter_map(move |(key, path)| registry_string(key, path, name))
}

#[cfg(windows)]
pub(super) fn registered_paths(path: &str, name: &str) -> impl Iterator<Item = PathBuf> {
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(move |key| registry_string(key, path, name).map(PathBuf::from))
        .filter(|dir| dir.is_absolute())
}

#[cfg(windows)]
fn registry_string(key: HKEY, path: &str, name: &str) -> Option<std::ffi::OsString> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    // RegGetValueW 展开 REG_EXPAND_SZ；容量按 Windows 环境变量上限计算，长度以字节计。
    let mut buffer = vec![0u16; 32768];
    let mut bytes = (buffer.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            key,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let value = buffer.get(..bytes as usize / 2)?;
    (result == 0).then(|| OsString::from_wide(value.strip_suffix(&[0]).unwrap_or(value)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_prefix_supports_moved_and_quoted_paths_without_shell_expansion() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let config = home.join(".npmrc");
        let moved = home.join("迁移 npm");
        std::fs::write(
            &config,
            format!("# prefix=ignored\nprefix = \"{}\"\n", moved.display()),
        )
        .unwrap();
        assert_eq!(npm_prefix(&config, home), Some(moved.clone()));
        std::fs::write(&config, "\u{feff}prefix=${USERPROFILE}/迁移 npm\r\n").unwrap();
        assert_eq!(npm_prefix(&config, home), Some(moved));
        for value in [
            "prefix=.",
            "prefix=../bin",
            "prefix=$(npm prefix -g)",
            "; prefix=~/bin",
        ] {
            std::fs::write(&config, value).unwrap();
            assert!(npm_prefix(&config, home).is_none());
        }
    }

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
            {
                let mut expected = vec![root, bin];
                if cfg!(target_os = "macos") {
                    expected.push(tmp.path().join("other/lib"));
                }
                expected.push(other);
                expected
            }
        );
    }
}
