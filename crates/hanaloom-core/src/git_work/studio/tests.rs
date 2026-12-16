use super::*;
use crate::{ReasoningEffort, RuntimeKind};
use std::fs;

struct TestProject {
    _temp: tempfile::TempDir,
    store: Store,
    owner: String,
    root: std::path::PathBuf,
    output: std::path::PathBuf,
}

impl TestProject {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("source");
        let output = temp.path().join("output");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&output).unwrap();
        let mut store = Store::open(&temp.path().join("test.db")).unwrap();
        let tx = store.connection.transaction().unwrap();
        let mut state = Store::snapshot_from(&tx).unwrap();
        let id = uid();
        let owner = uid();
        state.projects.push(Project {
            id: id.clone(),
            name: "书店".into(),
            path: root.to_string_lossy().into(),
        });
        state.sessions.push(Session {
            id: owner.clone(),
            title: "创作".into(),
            project_id: id,
            archived: false,
            members: vec![Member {
                id: uid(),
                name: "作者".into(),
                runtime: RuntimeKind("codex".into()),
                prompt: String::new(),
                permission: PermissionMode::Workspace,
                model: None,
                native_model: None,
                mcp_ids: Some(vec![]),
                bindings: vec![],
                reasoning: ReasoningEffort::OfficialDefault,
            }],
        });
        commit_snapshot(&tx, &mut state, "test").unwrap();
        tx.commit().unwrap();
        Self {
            _temp: temp,
            store,
            owner,
            root,
            output: output.canonicalize().unwrap(),
        }
    }

    fn prepare(&self, action: StudioAction) -> Result<StudioPreparation, AppError> {
        self.store.prepare_in(
            &self.owner,
            self.store.snapshot().unwrap().revision,
            action,
            &self.output,
        )
    }

    fn apply(&mut self, action: StudioAction) -> Result<StudioCommit, AppError> {
        let prepared = self.prepare(action)?;
        self.store.studio_commit(prepared)
    }

    fn save(&mut self) -> String {
        self.apply(StudioAction::Checkpoint {
            title: "存档".into(),
            automatic: None,
        })
        .unwrap();
        let StudioResult::Versions { versions } = self
            .store
            .studio_read(&self.owner, StudioQuery::Versions)
            .unwrap()
        else {
            panic!()
        };
        versions[0].id.clone()
    }

    fn tree(&self, id: &str) -> Tree {
        let state = self.store.snapshot().unwrap();
        self.store
            .studio_tree(&state, &state.sessions[0], id)
            .unwrap()
    }

    fn pick(&self, base: &str, source: &str, path: &str, block: usize) -> StudioPick {
        let left = self.tree(base);
        let right = self.tree(source);
        let file = files::inspect(
            left.bytes(&self.store, path).unwrap().as_deref(),
            right.bytes(&self.store, path).unwrap().as_deref(),
        );
        StudioPick {
            path: path.into(),
            source: source.into(),
            before: left.files.get(path).cloned(),
            after: right.files.get(path).cloned(),
            hunks: vec![file.hunks[block].clone()],
        }
    }
}

#[test]
fn merge_preserves_crlf_and_refuses_overlapping_or_forged_lines() {
    let mut p = TestProject::new();
    let file = p.root.join("story.txt");
    fs::write(&file, "A\r\n桥\r\nB").unwrap();
    let base = p.save();
    fs::write(&file, "甲\r\n桥\r\n乙").unwrap();
    let first = p.save();
    fs::write(&file, "丙\r\n桥\r\n丁").unwrap();
    let second = p.save();
    let merge = |p: &TestProject, picks| StudioAction::Combine {
        title: "合并".into(),
        base: base.clone(),
        stamp: p.tree(&base).stamp(),
        picks,
    };
    let overlap = merge(
        &p,
        vec![
            p.pick(&base, &first, "story.txt", 0),
            p.pick(&base, &second, "story.txt", 0),
        ],
    );
    assert!(matches!(p.prepare(overlap),Err(e) if e.code=="studio_overlap"));
    let mut invalid = p.pick(&base, &first, "story.txt", 0);
    invalid.hunks[0].after = "外部内容".into();
    assert!(matches!(p.prepare(merge(&p,vec![invalid])),Err(e) if e.code=="studio_conflict"));
    let valid = merge(
        &p,
        vec![
            p.pick(&base, &first, "story.txt", 0),
            p.pick(&base, &second, "story.txt", 1),
        ],
    );
    let result = p.apply(valid).unwrap();
    let path = p.store.snapshot().unwrap().projects[1].path.clone();
    assert_eq!(
        fs::read_to_string(Path::new(&path).join("story.txt")).unwrap(),
        "甲\r\n桥\r\n丁"
    );
    assert_eq!(fs::read_to_string(file).unwrap(), "丙\r\n桥\r\n丁");
    assert!(result.launches.is_empty());
}

#[test]
fn checkpoints_share_content_and_rollback_removes_only_uncommitted_copies() {
    let mut p = TestProject::new();
    fs::write(p.root.join("book"), [0, 55, 0, 45]).unwrap();
    fs::write(p.root.join(".env"), "example").unwrap();
    fs::create_dir(p.root.join("node_modules")).unwrap();
    fs::write(p.root.join("node_modules/index"), "ignore").unwrap();
    let original = p.save();
    let copy = p
        .prepare(StudioAction::Fork {
            title: "分叉".into(),
            source: original.clone(),
        })
        .unwrap();
    assert_eq!(p.tree(&original).files.len(), 1);
    p.save();
    assert!(matches!(p.store.studio_commit(copy),Err(e) if e.code=="studio_conflict"));
    assert_eq!(fs::read_dir(&p.output).unwrap().count(), 0);
    let count = || {
        p.store
            .connection
            .query_row("SELECT count(*) FROM studio_blobs", [], |r| {
                r.get::<_, u32>(0)
            })
            .unwrap()
    };
    assert_eq!(count(), 1);
    forget(&p.store.connection, &p.owner, false).unwrap();
    assert_eq!(count(), 0);
    assert!(p.root.join("book").is_file());
}

#[test]
fn restore_is_scoped_and_stale_file_is_never_overwritten() {
    let mut p = TestProject::new();
    let file = p.root.join("entry.txt");
    fs::write(&file, "旧\n中\n旧").unwrap();
    let original = p.save();
    fs::write(&file, "新\n中\n新").unwrap();
    let action = StudioAction::Restore {
        stamp: p.tree("current").stamp(),
        pick: p.pick("current", &original, "entry.txt", 0),
    };
    let prepared = p.prepare(action).unwrap();
    fs::write(&file, "用户新改动").unwrap();
    assert!(matches!(p.store.studio_commit(prepared),Err(e) if e.code=="studio_conflict"));
    assert_eq!(fs::read_to_string(file).unwrap(), "用户新改动");
    for bad in [
        "../entry.txt",
        "C:/root",
        "dir/../abc",
        ".git/index",
        ".env.local",
        "dir/secret.key",
        "a\\b",
    ] {
        assert!(!files::allowed(bad));
    }
}

#[test]
fn decision_thresholds_do_not_start_runs_or_treat_bad_input_as_evidence() {
    let mut p = TestProject::new();
    let file = p.root.join("usage.json");
    fs::write(&file, r#"{"legacy":3}"#).unwrap();
    let draft = DecisionDraft {
        choice: "维持旧版".into(),
        reason: "仍有用户".into(),
        alternative: "关闭旧版".into(),
        rule: DecisionRule::Below {
            path: "usage.json".into(),
            pointer: "/legacy".into(),
            threshold: 3.0,
        },
    };
    let revision = p.store.snapshot().unwrap().revision;
    p.store
        .studio_decide(
            &p.owner,
            revision,
            StudioAction::Remember {
                id: None,
                draft,
                run_id: None,
            },
        )
        .unwrap();
    let read = |p: &TestProject| {
        let StudioResult::Decisions { mut decisions, .. } = p
            .store
            .studio_read(&p.owner, StudioQuery::Decisions { overview: None })
            .unwrap()
        else {
            panic!()
        };
        decisions.remove(0)
    };
    assert_eq!(read(&p).state, DecisionState::Watching);
    fs::write(&file, "invalid").unwrap();
    assert_eq!(read(&p).state, DecisionState::Unavailable);
    fs::write(&file, r#"{"legacy":2}"#).unwrap();
    let hit = read(&p);
    assert_eq!(hit.state, DecisionState::Triggered);
    let acknowledge = StudioAction::Acknowledge {
        id: hit.id,
        observation: hit.observation.unwrap(),
    };
    p.store
        .studio_decide(&p.owner, revision + 1, acknowledge)
        .unwrap();
    assert_eq!(read(&p).state, DecisionState::Acknowledged);
    assert!(p.store.chat_page(&p.owner, None).unwrap().runs.is_empty());
    fs::write(&file, r#"{"legacy":1.5}"#).unwrap();
    assert_eq!(read(&p).state, DecisionState::Triggered);
}

#[test]
fn changing_a_variant_project_never_exposes_the_new_directory() {
    let mut p = TestProject::new();
    fs::write(p.root.join("page.txt"), "旧版").unwrap();
    let source = p.save();
    let child = p
        .apply(StudioAction::Fork {
            title: "分支".into(),
            source,
        })
        .unwrap()
        .receipt
        .sessions
        .remove(0);
    let StudioResult::Versions { versions } = p
        .store
        .studio_read(&p.owner, StudioQuery::Versions)
        .unwrap()
    else {
        panic!()
    };
    let id = versions[0].id.clone();
    assert_eq!(p.tree(&id).files.len(), 1);
    let tx = p.store.connection.transaction().unwrap();
    let mut s = Store::snapshot_from(&tx).unwrap();
    let other = s.projects[0].id.clone();
    s.sessions
        .iter_mut()
        .find(|s| s.id == child)
        .unwrap()
        .project_id = other;
    commit_snapshot(&tx, &mut s, "test").unwrap();
    tx.commit().unwrap();
    let inspect = StudioQuery::Inspect {
        base: "current".into(),
        source: id.clone(),
        path: "page.txt".into(),
    };
    assert!(p.store.studio_read(&p.owner, inspect).is_err());
    let StudioResult::Versions { versions } = p
        .store
        .studio_read(&p.owner, StudioQuery::Versions)
        .unwrap()
    else {
        panic!()
    };
    assert!(versions.iter().all(|v| v.id != id));
}

#[test]
fn restores_a_missing_directory_without_overwriting_new_files_or_bypassing_read_only() {
    let mut p = TestProject::new();
    let file = p.root.join("chapters/one/title.md");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "开篇").unwrap();
    let source = p.save();
    fs::remove_file(&file).unwrap();
    fs::remove_dir(p.root.join("chapters/one")).unwrap();
    fs::remove_dir(p.root.join("chapters")).unwrap();
    let action = |p: &TestProject| StudioAction::Restore {
        stamp: p.tree("current").stamp(),
        pick: StudioPick {
            path: "chapters/one/title.md".into(),
            source: source.clone(),
            before: None,
            after: Some(files::digest("开篇".as_bytes())),
            hunks: vec![],
        },
    };
    p.apply(action(&p)).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "开篇");
    fs::remove_file(&file).unwrap();
    let prepared = p.prepare(action(&p)).unwrap();
    fs::write(&file, "新文件").unwrap();
    assert!(matches!(p.store.studio_commit(prepared),Err(e) if e.code=="studio_conflict"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "新文件");
    let tx = p.store.connection.transaction().unwrap();
    let mut state = Store::snapshot_from(&tx).unwrap();
    state.sessions[0].members[0].permission = PermissionMode::ReadOnly;
    commit_snapshot(&tx, &mut state, "test").unwrap();
    tx.commit().unwrap();
    assert!(matches!(p.prepare(action(&p)),Err(e) if e.code=="studio_read_only"));
}

#[test]
fn decision_overview_contains_only_counts_and_stays_with_the_original_project() {
    let mut p = TestProject::new();
    let source = p.save();
    let child = p
        .apply(StudioAction::Fork {
            title: "另一会话".into(),
            source,
        })
        .unwrap()
        .receipt
        .sessions
        .remove(0);
    let draft = DecisionDraft {
        choice: "审议".into(),
        reason: "观察期结束".into(),
        alternative: String::new(),
        rule: DecisionRule::Date {
            at: "2020-01-01T00:00:00Z".into(),
        },
    };
    let revision = p.store.snapshot().unwrap().revision;
    let command = |run_id| StudioAction::Remember {
        id: None,
        draft: draft.clone(),
        run_id,
    };
    assert!(
        p.store
            .studio_decide(&p.owner, revision, command(Some(uid())))
            .is_err()
    );
    p.store
        .studio_decide(&p.owner, revision, command(None))
        .unwrap();
    let check = |p: &TestProject, enabled| {
        let StudioResult::Decisions {
            decisions,
            reminders,
            watching,
        } = p
            .store
            .studio_read(
                &child,
                StudioQuery::Decisions {
                    overview: Some(enabled),
                },
            )
            .unwrap()
        else {
            panic!()
        };
        assert!(decisions.is_empty());
        (reminders, watching)
    };
    assert_eq!(check(&p, false), (BTreeMap::new(), false));
    assert_eq!(
        check(&p, true),
        (BTreeMap::from([(p.owner.clone(), 1)]), true)
    );
    let project = p.store.snapshot().unwrap().sessions[0].project_id.clone();
    forget(&p.store.connection, &project, true).unwrap();
    assert_eq!(check(&p, true), (BTreeMap::new(), false));
}

#[test]
fn inspect_obeys_git_ignores_and_large_file_preview_is_bounded() {
    let mut p = TestProject::new();
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&p.root)
        .output()
        .unwrap();
    assert!(git.status.success());
    fs::write(p.root.join(".gitignore"), "private.txt\n").unwrap();
    fs::write(p.root.join("private.txt"), "私有").unwrap();
    fs::write(p.root.join("hello.txt"), "原文").unwrap();
    fs::write(p.root.join("asset.bin"), vec![0; 3 * 1024 * 1024 + 1]).unwrap();
    let source = p.save();
    fs::write(p.root.join("hello.txt"), "新文").unwrap();
    let preview = |name: &str| {
        let StudioResult::Inspect { file } = p
            .store
            .studio_read(
                &p.owner,
                StudioQuery::Inspect {
                    base: "current".into(),
                    source: source.clone(),
                    path: name.into(),
                },
            )
            .unwrap()
        else {
            panic!()
        };
        file
    };
    let ignored = preview("private.txt");
    assert!(ignored.before.is_none() && ignored.after.is_none());
    let large = preview("asset.bin");
    assert!(large.before.is_none() && large.after.is_none());
    let edit = preview("hello.txt");
    assert_eq!(
        (edit.before.as_deref(), edit.after.as_deref()),
        (Some("新文"), Some("原文"))
    );
}
