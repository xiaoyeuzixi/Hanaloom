use super::*;
use tempfile::tempdir;

#[test]
fn resumed_edits_join_only_when_contents_are_continuous() {
    let dir = tempdir().unwrap();
    let work = dir.path().join("work");
    fs::create_dir(&work).unwrap();
    let mut store = Store::open(&dir.path().join("chat.db")).unwrap();
    store
        .connection
        .execute(
            "INSERT INTO chat_runs VALUES ('worker','session','running','{\"wakeCount\":1}')",
            [],
        )
        .unwrap();
    let path = work.join("index.html");
    let write = |store: &mut Store, text: &str| {
        let mut capture = EditCapture::start(&work).unwrap();
        fs::write(&path, text).unwrap();
        let edits = capture
            .finish(&BTreeSet::from(["index.html".into()]))
            .unwrap();
        store.record_file_edits("worker", &capture, &edits).unwrap();
    };
    fs::write(&path, "初稿\n").unwrap();
    write(&mut store, "第一版\n");
    write(&mut store, "第二版\n继续\n");
    let read = |store: &Store| store.edit_content("worker", "index.html").unwrap();
    assert_eq!(
        read(&store),
        (Some("初稿\n".into()), Some("第二版\n继续\n".into()), false)
    );
    fs::write(&path, "第三方改动\n").unwrap();
    write(&mut store, "校对后\n");
    assert_eq!(read(&store).1.as_deref(), Some("第二版\n继续\n"));
}

#[test]
fn unobserved_existing_files_never_become_undoable_creations() {
    for git in [false, true] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let subdir = if git { "private" } else { "node_modules" };
        fs::create_dir(root.join(subdir)).unwrap();
        let original = format!("{subdir}/original.txt");
        fs::write(root.join(&original), "原内容").unwrap();
        if git {
            Repo(root).require(&["init", "-b", "main"], "init").unwrap();
            fs::write(root.join(".gitignore"), "private/\n").unwrap();
        }
        let mut capture = EditCapture::start(root).unwrap();
        if git {
            fs::write(root.join(".gitignore"), "").unwrap();
        }
        fs::write(root.join(&original), "编辑后的内容").unwrap();
        fs::write(root.join("created.txt"), "新文件").unwrap();
        let edits = capture
            .finish(&BTreeSet::from([original, "created.txt".into()]))
            .unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].path, "created.txt");
        assert!(edits[0].before.is_none());
    }
}

#[test]
fn crlf_baseline_preserves_the_working_bytes_in_a_git_subdirectory() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let repo = Repo(root);
    repo.require(&["init", "-b", "main"], "init").unwrap();
    fs::write(root.join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    let sub = root.join("资料");
    fs::create_dir(&sub).unwrap();
    let path = sub.join("交接.txt");
    fs::write(&path, "未改\r\n旧行\r\n").unwrap();
    repo.require(&["add", "."], "add").unwrap();
    repo.require(&["commit", "-m", "起点"], "commit").unwrap();
    let mut capture = EditCapture::start(&sub).unwrap();
    fs::write(&path, "未改\r\n新行\r\n").unwrap();
    let edits = capture
        .finish(&BTreeSet::from(["交接.txt".into()]))
        .unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].before.as_deref(), Some("未改\r\n旧行\r\n"));
    assert_eq!((edits[0].added, edits[0].removed), (1, 1));
}

#[test]
fn explicitly_opened_ignored_subdirectory_uses_its_own_baseline() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    Repo(root).require(&["init", "-b", "main"], "init").unwrap();
    fs::write(root.join(".gitignore"), ".local/\n").unwrap();
    let project = root.join(".local/工作区");
    fs::create_dir_all(&project).unwrap();
    let note = project.join("项目笔记.md");
    fs::write(&note, "旧内容\n").unwrap();
    let mut capture = EditCapture::start(&project).unwrap();
    fs::write(&note, "新内容\n").unwrap();
    fs::write(project.join("其他人.md"), "其他改动\n").unwrap();
    let edits = capture
        .finish(&BTreeSet::from([note.to_string_lossy().to_string()]))
        .unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].path, "项目笔记.md");
    assert_eq!(edits[0].before.as_deref(), Some("旧内容\n"));
    assert_eq!(edits[0].after.as_deref(), Some("新内容\n"));
    assert!(capture.finish(&BTreeSet::new()).unwrap().is_empty());
}

#[test]
fn first_local_repository_keeps_original_edits_and_rejects_subsequent_branch_switches() {
    use crate::git_work::workspace::ensure_project_git;
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("old.ts"), "before\n").unwrap();
    let mut capture = EditCapture::start(root).unwrap();
    let initial = ensure_project_git(root).unwrap();
    assert!(initial.created && !initial.has_commits);
    let next = ensure_project_git(root).unwrap();
    assert!(!next.created && !next.has_commits);
    fs::write(root.join("old.ts"), "after\n").unwrap();
    fs::write(root.join("new.ts"), "new\n").unwrap();
    let paths = BTreeSet::from(["old.ts".into(), "new.ts".into(), ".git/HEAD".into()]);
    let edits = capture.finish(&paths).unwrap();
    assert_eq!(capture.workspace_ref, "refs/heads/main");
    assert_eq!(edits.len(), 2);
    assert!(
        edits
            .iter()
            .any(|e| e.before.as_deref() == Some("before\n")
                && e.after.as_deref() == Some("after\n"))
    );
    assert!(
        edits
            .iter()
            .any(|e| e.path == "new.ts" && e.before.is_none())
    );
    let repo = Repo(root);
    assert!(repo.revision("HEAD^{commit}").unwrap().is_none());
    assert!(repo.require(&["ls-files"], "index").unwrap().is_empty());
    repo.require(&["symbolic-ref", "HEAD", "refs/heads/other"], "switch")
        .unwrap();
    assert!(capture.finish(&paths).is_err());
    let child = root.join("child");
    fs::create_dir(&child).unwrap();
    assert!(!ensure_project_git(&child).unwrap().created);
    assert!(!child.join(".git").exists());
    assert_eq!(workspace_ref(&child).unwrap(), "refs/heads/other");
}
