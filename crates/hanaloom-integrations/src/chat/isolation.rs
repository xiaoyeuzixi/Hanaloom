use std::{path::Path, process::Command};

/// 清除继承的工具配置与认证覆盖项，仅对子进程设置独立目录，不改宿主环境。
pub(crate) fn apply(command: &mut Command, profile: &Path) {
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if [
            "OPENAI_",
            "ANTHROPIC_",
            "CLAUDE_",
            "CODEX_",
            "DSH_",
            "PI_",
            "QWEN_",
            "GEMINI_",
            "GOOGLE_",
            "COPILOT_",
            "OPENCODE_",
            "KILO_",
            "CODEBUDDY_",
            "KIMI_",
            "CLINE_",
            "ZCODE_",
            "HANALOOM_MODEL_",
            "HANABI_MODEL_",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
            || matches!(name.as_str(), "GITHUB_TOKEN" | "GH_TOKEN")
        {
            command.env_remove(key);
        }
    }
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
    ] {
        command.env(key, profile);
    }
}

/// 将 CLI 的可写临时根限制到本次运行，避免授权整个 Windows 用户临时目录。
pub(super) fn apply_chat(
    command: &mut Command,
    profile: &Path,
) -> Result<(), hanaloom_core::AppError> {
    let temp = profile.join("tmp");
    std::fs::create_dir(&temp).map_err(|_| {
        hanaloom_core::AppError::new("run_directory", "无法创建本次会话的临时目录。")
    })?;
    apply(command, profile);
    for name in ["TEMP", "TMP", "TMPDIR"] {
        command.env(name, &temp);
    }
    // Python 显式编译也会写入字节码。保留编译能力，缓存随本次运行回收。
    command.env("PYTHONPYCACHEPREFIX", temp.join("pycache"));
    #[cfg(windows)]
    command.env(
        "PSModuleAnalysisCachePath",
        temp.join("ModuleAnalysisCache"),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_paths_are_child_only_and_original_files_are_untouched() {
        let original = std::env::var_os("USERPROFILE");
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("original.json");
        std::fs::write(&config, b"existing configuration").unwrap();
        let profile = root.path().join("isolated");
        let mut command = Command::new("test-agent");
        std::fs::create_dir(&profile).unwrap();
        apply_chat(&mut command, &profile).unwrap();
        let temp = profile.join("tmp");
        assert!(temp.is_dir());
        for name in ["TEMP", "TMP", "TMPDIR"] {
            assert!(
                command
                    .get_envs()
                    .any(|(key, value)| key == name && value == Some(temp.as_os_str()))
            );
        }
        #[cfg(windows)]
        assert!(command.get_envs().any(|(key, value)| {
            key == "PSModuleAnalysisCachePath"
                && value == Some(temp.join("ModuleAnalysisCache").as_os_str())
        }));
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == "PYTHONPYCACHEPREFIX"
                    && value == Some(temp.join("pycache").as_os_str()))
        );
        assert_eq!(std::env::var_os("USERPROFILE"), original);
        assert_eq!(std::fs::read(config).unwrap(), b"existing configuration");
        assert!(
            command
                .get_envs()
                .any(|(k, v)| k == "USERPROFILE" && v == Some(profile.as_os_str()))
        );
    }
}
