use super::*;

static RUNNING: AtomicBool = AtomicBool::new(false);

fn prepare(dir: &Path, name: &str) -> Workspace {
    let profile = dir.join(name);
    fs::create_dir_all(profile.join("workspace")).unwrap();
    let mut cmd = Command::new("node");
    cmd.current_dir(dir.join("project"));
    Workspace::prepare(&mut cmd, &profile, &PermissionMode::Workspace, &RUNNING)
        .unwrap()
        .unwrap()
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    fs::create_dir_all(root.join("空目录")).unwrap();
    fs::write(root.join("a.txt"), "original").unwrap();
    fs::write(root.join(".hidden"), "x").unwrap();
    dir
}

#[test]
fn powershell_cache_stays_local_without_hiding_project_files() {
    let dir = fixture();
    let view = prepare(dir.path(), "a");
    let relative = Path::new("Microsoft/Windows/PowerShell/ModuleAnalysisCache");
    let cache = view.work.join(relative);
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    fs::write(&cache, b"PSMODULECACHE\x01test").unwrap();
    view.sync(true, &RUNNING).unwrap();
    assert!(!view.root.join("Microsoft").exists());
    assert!(view.published().unwrap().is_empty());
    fs::write(cache.with_file_name("project.ps1"), b"fixture").unwrap();
    view.sync(true, &RUNNING).unwrap();
    assert!(
        view.root
            .join(relative)
            .with_file_name("project.ps1")
            .exists()
    );
    assert!(!view.root.join(relative).exists());
    fs::write(&cache, b"project data").unwrap();
    view.sync(true, &RUNNING).unwrap();
    assert_eq!(fs::read(view.root.join(relative)).unwrap(), b"project data");
    fs::write(&cache, b"PSMODULECACHE\x01updated").unwrap();
    view.sync(true, &RUNNING).unwrap();
    assert_eq!(
        fs::read(view.root.join(relative)).unwrap(),
        b"PSMODULECACHE\x01updated"
    );
}

#[test]
fn newly_initialized_git_metadata_is_never_transferred_between_members() {
    let dir = fixture();
    let view = prepare(dir.path(), "a");
    fs::create_dir(view.root.join(".git")).unwrap();
    fs::write(view.root.join(".git/HEAD"), "original").unwrap();
    view.sync(false, &RUNNING).unwrap();
    assert!(!view.work.join(".git").exists());
    fs::create_dir(view.work.join(".git")).unwrap();
    fs::write(view.work.join(".git/HEAD"), "private").unwrap();
    fs::write(view.work.join("new.ts"), "export {}").unwrap();
    view.sync(true, &RUNNING).unwrap();
    assert_eq!(view.published().unwrap(), ["new.ts"]);
    assert_eq!(
        fs::read_to_string(view.root.join(".git/HEAD")).unwrap(),
        "original"
    );
}

#[test]
fn actual_writes_belong_to_their_authors_across_handoffs() {
    let dir = fixture();
    let a = prepare(dir.path(), "a");
    let b = prepare(dir.path(), "b");
    fs::create_dir(a.work.join("新文件夹")).unwrap();
    fs::write(a.work.join("新文件夹/说明.md"), "hello").unwrap();
    fs::remove_dir(a.work.join("空目录")).unwrap();
    fs::remove_file(a.work.join(".hidden")).unwrap();
    a.sync(true, &RUNNING).unwrap();
    b.sync(false, &RUNNING).unwrap();
    assert_eq!(
        fs::read_to_string(b.work.join("新文件夹/说明.md")).unwrap(),
        "hello"
    );
    assert!(!b.work.join("空目录").exists());
    assert!(!b.work.join(".hidden").exists());
    fs::write(b.work.join("answer.txt"), "world").unwrap();
    b.sync(true, &RUNNING).unwrap();
    a.sync(false, &RUNNING).unwrap();
    assert_eq!(
        fs::read_to_string(a.work.join("answer.txt")).unwrap(),
        "world"
    );
    a.sync(true, &RUNNING).unwrap();
    assert_eq!(a.published().unwrap(), [".hidden", "新文件夹/说明.md"]);
    assert_eq!(b.published().unwrap(), ["answer.txt"]);
}

#[test]
fn conflict_and_cancellation_preserve_original_files() {
    let dir = fixture();
    let a = prepare(dir.path(), "a");
    fs::write(a.work.join("a.txt"), "agent").unwrap();
    fs::write(a.work.join("added"), "new").unwrap();
    let cancelled = AtomicBool::new(true);
    assert_eq!(a.sync(true, &cancelled).unwrap_err().code, "cancelled");
    assert!(!a.root.join("added").exists());
    fs::write(a.root.join("a.txt"), "user").unwrap();
    assert_eq!(
        a.sync(true, &RUNNING).unwrap_err().code,
        "workspace_conflict"
    );
    assert_eq!(
        a.sync(false, &RUNNING).unwrap_err().code,
        "workspace_conflict"
    );
    assert_eq!(fs::read_to_string(a.root.join("a.txt")).unwrap(), "user");
    assert!(!a.root.join("added").exists());
    assert!(a.published().unwrap().is_empty());
}

#[test]
fn failure_in_last_directory_rolls_back_previous_files() {
    let dir = fixture();
    let a = prepare(dir.path(), "a");
    fs::write(a.root.join("空目录/user.txt"), "user").unwrap();
    fs::remove_dir(a.work.join("空目录")).unwrap();
    fs::write(a.work.join("a.txt"), "agent").unwrap();
    fs::write(a.work.join("new.txt"), "agent").unwrap();
    fs::remove_file(a.work.join(".hidden")).unwrap();
    assert_eq!(
        a.sync(true, &RUNNING).unwrap_err().code,
        "workspace_conflict"
    );
    assert_eq!(
        fs::read_to_string(a.root.join("a.txt")).unwrap(),
        "original"
    );
    assert_eq!(fs::read_to_string(a.root.join(".hidden")).unwrap(), "x");
    assert_eq!(
        fs::read_to_string(a.root.join("空目录/user.txt")).unwrap(),
        "user"
    );
    assert!(!a.root.join("new.txt").exists());
    assert!(a.published().unwrap().is_empty());
}

#[test]
fn a_link_replacing_a_tracked_item_is_never_a_deletion() {
    let dir = fixture();
    let a = prepare(dir.path(), "a");
    fs::remove_file(a.work.join("a.txt")).unwrap();
    junction::create(dir.path().join("project"), a.work.join("a.txt")).unwrap();
    assert_eq!(
        a.sync(true, &RUNNING).unwrap_err().code,
        "workspace_conflict"
    );
    assert_eq!(
        fs::read_to_string(a.root.join("a.txt")).unwrap(),
        "original"
    );
    junction::delete(a.work.join("a.txt")).unwrap();
}

#[test]
fn shared_dependencies_are_excluded_from_both_directions() {
    let dir = fixture();
    let deps = dir.path().join("project/node_modules");
    fs::create_dir(&deps).unwrap();
    fs::write(deps.join("dependency.js"), "unchanged").unwrap();
    let a = prepare(dir.path(), "a");
    assert!(junction::exists(a.work.join("node_modules")).unwrap());
    a.sync(true, &RUNNING).unwrap();
    a.sync(false, &RUNNING).unwrap();
    assert!(a.published().unwrap().is_empty());
    junction::delete(a.work.join("node_modules")).unwrap();
    assert_eq!(
        fs::read_to_string(deps.join("dependency.js")).unwrap(),
        "unchanged"
    );
}
