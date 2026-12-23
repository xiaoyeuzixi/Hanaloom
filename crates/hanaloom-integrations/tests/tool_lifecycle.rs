use hanaloom_core::{RuntimeEntry, ToolInstallation, ToolUpdate, ToolUpdateStatus as Status};
use hanaloom_integrations::tool_lifecycle::{compare_versions, needs_check, uninstall};

#[test]
fn runtime_repair_never_falls_back_to_agent_installation() {
    let temp = tempfile::tempdir().unwrap();
    let result = hanaloom_integrations::installer::install_or_repair(
        "missing-test-tool",
        temp.path(),
        Default::default(),
        None,
        true,
        |_, _| panic!("修复目标已移除时不应开始安装"),
    );
    assert!(matches!(result, Err(error) if error.code == "installation_missing"));
    assert!(temp.path().read_dir().unwrap().next().is_none());
}

#[test]
fn versions_respect_numeric_prerelease_and_build_precedence() {
    assert_eq!(compare_versions(Some("1.9.0"), "1.10.0"), Status::Available);
    assert_eq!(
        compare_versions(Some("1.0.0-rc.9"), "1.0.0-rc.10"),
        Status::Available
    );
    assert_eq!(
        compare_versions(Some("1.0.0-rc.10"), "1.0.0"),
        Status::Available
    );
    assert_eq!(compare_versions(Some("2.0.0"), "1.0.0"), Status::Current);
    assert_eq!(
        compare_versions(Some("1.0.0+build.2"), "1.0.0+build.1"),
        Status::Current
    );
    assert_eq!(compare_versions(Some("1.0.0"), "1.0.0"), Status::Current);
    assert_eq!(compare_versions(None, "1.0.0"), Status::Unknown);
    assert_eq!(compare_versions(Some("unknown"), "1.0.0"), Status::Unknown);
}

#[test]
fn update_cache_expires_and_never_treats_failed_or_changed_versions_as_current() {
    let mut runtime = RuntimeEntry {
        reasoning_efforts: Vec::new(),
        chat_images: true,
        id: "codex".into(),
        name: "Codex".into(),
        project_permissions: Vec::new(),
        installed: true,
        source_url: String::new(),
        transport: String::new(),
        note: String::new(),
        installed_version: Some("1.0.0".into()),
        latest_version: None,
        installable: true,
        managed: true,
        runnable: true,
        using_system: false,
        needs_node: false,
    };
    let mut cached = ToolUpdate {
        runtime_id: "codex".into(),
        installed_version: Some("1.0.0".into()),
        latest_version: Some("1.1.0".into()),
        checked_at: 100,
        status: Status::Available,
        message: String::new(),
    };
    assert!(!needs_check(&runtime, Some(&cached), 200, false));
    assert!(needs_check(&runtime, Some(&cached), 200, true));
    assert!(needs_check(&runtime, Some(&cached), 21700, false));
    assert!(needs_check(&runtime, Some(&cached), 99, false));
    cached.status = Status::Failed;
    assert!(needs_check(&runtime, Some(&cached), 401, false));
    runtime.installed_version = Some("1.2.0".into());
    assert!(needs_check(&runtime, Some(&cached), 200, false));
    runtime.installed = false;
    assert!(!needs_check(&runtime, None, 200, true));
}

fn installation(runtime: &str, root: &std::path::Path) -> ToolInstallation {
    ToolInstallation {
        runtime_id: runtime.into(),
        version: "1.0.0".into(),
        root: root.to_string_lossy().into(),
        entry: root.join("entry.js").to_string_lossy().into(),
        node_based: true,
    }
}

#[test]
fn uninstall_removes_only_owned_tool_tree_and_can_retry_after_removal() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("中文 应用数据");
    let owned = data.join("tools/codex/old-version");
    let other_tool = data.join("tools/deepSeekHarness");
    let outside = temp.path().join("system-install");
    for path in [&owned, &other_tool, &outside, &data.join("profiles")] {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("keep.txt"), "fixture").unwrap();
    }
    // 安装登记异常时，外部目录和受管版本都必须保留。
    let wrong = installation("codex", &outside);
    assert_eq!(
        uninstall(&data, &wrong).unwrap_err().code,
        "unsafe_uninstall"
    );
    assert!(owned.join("keep.txt").is_file());
    let tool = installation("codex", &owned);
    uninstall(&data, &tool).unwrap();
    assert!(!data.join("tools/codex").exists());
    assert!(outside.join("keep.txt").is_file());
    assert!(other_tool.join("keep.txt").is_file());
    assert!(data.join("profiles/keep.txt").is_file());
    uninstall(&data, &tool).unwrap();
    assert!(uninstall(&data, &installation("../system-install", &outside)).is_err());
}

#[cfg(windows)]
#[test]
fn uninstall_rejects_directory_links_before_removing_any_file() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("app");
    let owned = data.join("tools/codex/version");
    let outside = temp.path().join("external");
    std::fs::create_dir_all(&owned).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), "fixture").unwrap();
    std::fs::write(owned.join("entry.js"), "fixture").unwrap();
    // Junction 无需开启开发者模式，仍能覆盖 Windows 目录重解析点边界。
    let shell = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let output = hanaloom_integrations::installer::process(&shell)
        .args(["-NoProfile", "-NonInteractive", "-Command", "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:HANALOOM_TEST_JUNCTION -Target $env:HANALOOM_TEST_OUTSIDE | Out-Null"])
        .env("HANALOOM_TEST_JUNCTION", owned.join("linked"))
        .env("HANALOOM_TEST_OUTSIDE", &outside)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        uninstall(&data, &installation("codex", &owned))
            .unwrap_err()
            .code,
        "unsafe_uninstall"
    );
    assert!(outside.join("keep.txt").is_file());
    assert!(owned.join("entry.js").is_file());
}
