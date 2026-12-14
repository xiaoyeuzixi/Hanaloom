use hanaloom_integrations::installer;
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

#[test]
fn rejects_unknown_packages_and_entries_outside_installation() {
    assert!(installer::package("arbitrary shell command").is_none());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("install");
    let package = installer::package("deepSeekHarness").unwrap();
    let package_root = root.join("node_modules").join(package.npm);
    std::fs::create_dir_all(&package_root).unwrap();
    std::fs::write(temp.path().join("outside.js"), "console.log('fixture');").unwrap();
    std::fs::write(
        package_root.join("package.json"),
        r#"{"name":"@deepseek-ai/dsh","bin":{"dsh":"../../../../outside.js"}}"#,
    )
    .unwrap();
    assert!(installer::resolve_entry(&root, package).is_err());
}

#[test]
fn verifies_node_entry_without_executing_install_scripts() {
    let temp = tempfile::tempdir().unwrap();
    let package = installer::package("deepSeekHarness").unwrap();
    let package_root = temp.path().join("node_modules").join(package.npm);
    std::fs::create_dir_all(&package_root).unwrap();
    std::fs::write(package_root.join("entry.js"), "console.log('fixture');").unwrap();
    std::fs::write(package_root.join("package.json"),r#"{"name":"@deepseek-ai/dsh","bin":{"dsh":"entry.js"},"scripts":{"postinstall":"THIS_MUST_NOT_EXECUTE"}}"#).unwrap();
    let (entry, node) = installer::resolve_entry(temp.path(), package).unwrap();
    assert!(node && entry.is_file());
}

#[test]
fn cancellation_before_spawn_does_not_start_a_process() {
    let temp = tempfile::tempdir().unwrap();
    let marker = temp.path().join("marker");
    let node = installer::node_path().unwrap();
    let mut command = installer::process(&node);
    command
        .args([
            "-e",
            "require('fs').writeFileSync(process.argv[1],'started')",
        ])
        .arg(&marker);
    assert_eq!(
        installer::wait_process(&mut command, &AtomicBool::new(true), Duration::from_secs(1))
            .unwrap_err()
            .code,
        "cancelled"
    );
    assert!(!marker.exists());
}

#[test]
fn timeout_stops_child_processes_and_keeps_the_call_bounded() {
    let node = installer::node_path().unwrap();
    let mut command = installer::process(&node);
    command.args(["-e", "setTimeout(()=>{},30000)"]);
    let started = Instant::now();
    assert_eq!(
        installer::wait_process(
            &mut command,
            &AtomicBool::new(false),
            Duration::from_millis(200)
        )
        .unwrap_err()
        .code,
        "tool_timeout"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn resolved_node_entry_can_launch_from_a_path_with_spaces() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("中文 工具");
    let package = installer::package("deepSeekHarness").unwrap();
    let package_root = root.join("node_modules").join(package.npm);
    std::fs::create_dir_all(&package_root).unwrap();
    std::fs::write(
        package_root.join("package.json"),
        r#"{"name":"@deepseek-ai/dsh","bin":{"dsh":"entry.js"}}"#,
    )
    .unwrap();
    std::fs::write(package_root.join("entry.js"), "process.exit(0);").unwrap();
    let (entry, _) = installer::resolve_entry(&root, package).unwrap();
    let mut command = installer::process(&installer::node_path().unwrap());
    command.arg(entry).current_dir(root);
    installer::wait_process(
        &mut command,
        &AtomicBool::new(false),
        Duration::from_secs(5),
    )
    .unwrap();
}
