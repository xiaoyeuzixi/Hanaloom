use super::*;
use tempfile::tempdir;

impl Repo<'_> {
    pub(super) fn commit_baseline(&self) {
        // 测试不依赖开发机的 Git 身份和签名配置，也不写入全局配置。
        self.require(
            &[
                "-c",
                "user.name=Hanaloom Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--no-gpg-sign",
                "-m",
                "基线",
            ],
            "commit",
        )
        .unwrap();
    }
}

fn text(result: WorkspaceResult) -> String {
    let WorkspaceResult::Preview {
        text: Some(text),
        truncated: false,
    } = result
    else {
        panic!("期待完整文本")
    };
    text
}

#[test]
fn each_side_of_the_index_uses_its_own_content() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let nested = root.join("资料");
    fs::create_dir(&nested).unwrap();
    let repo = Repo(&root);
    repo.require(&["init", "-b", "main"], "init").unwrap();
    for (name, body) in [
        ("说明.md", "起点"),
        ("旧名.txt", "保留内容"),
        ("删除.txt", "删除前"),
    ] {
        fs::write(nested.join(name), body).unwrap();
    }
    repo.require(&["add", "."], "add").unwrap();
    repo.commit_baseline();
    fs::write(nested.join("说明.md"), "索引正文").unwrap();
    repo.require(&["mv", "资料/旧名.txt", "资料/新名.txt"], "mv")
        .unwrap();
    repo.require(&["add", "资料/说明.md"], "add").unwrap();
    fs::write(nested.join("说明.md"), "工作树正文").unwrap();
    fs::remove_file(nested.join("删除.txt")).unwrap();
    fs::write(root.join("另一项目.txt"), "不能出现在子目录列表").unwrap();
    let list = status(&nested).unwrap().unwrap();
    assert_eq!(list.len(), 4);
    let rename = list.iter().find(|c| c.status == "R").unwrap();
    assert_eq!(rename.previous_path.as_deref(), Some("旧名.txt"));
    let staged = text(diff(&nested, "说明.md", ChangeGroup::Staged).unwrap());
    let unstaged = text(diff(&nested, "说明.md", ChangeGroup::Unstaged).unwrap());
    assert!(
        staged.contains("-起点") && staged.contains("+索引正文") && !staged.contains("工作树正文")
    );
    assert!(unstaged.contains("-索引正文") && unstaged.contains("+工作树正文"));
    assert!(text(diff(&nested, "删除.txt", ChangeGroup::Unstaged).unwrap()).contains("-删除前"));
    assert!(text(diff(&nested, "新名.txt", ChangeGroup::Staged).unwrap()).contains("rename from"));
    assert!(diff(&nested, "另一项目.txt", ChangeGroup::Untracked).is_err());
}

#[test]
fn previews_bound_bytes_and_stay_under_the_selected_root() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    assert!(status(&root).unwrap().is_none());
    for path in [
        "../other",
        "x/../y",
        r"C:\windows",
        "/absolute",
        "file:stream",
        ".GiT/config",
        "nul.txt",
        "foo/.",
    ] {
        assert!(file(&root, path).is_err(), "{path}");
    }
    let nested = root.join("中文");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("文本.md"), "# 正文\n").unwrap();
    assert_eq!(text(file(&root, "中文/文本.md").unwrap()), "# 正文\n");
    fs::write(
        root.join("large"),
        format!("{}字", "a".repeat(PREVIEW_BYTES - 1)),
    )
    .unwrap();
    assert!(
        matches!(file(&root,"large").unwrap(), WorkspaceResult::Preview {text:Some(value), truncated:true} if value.len()==PREVIEW_BYTES-1)
    );
    fs::write(root.join("binary"), b"\0\xff").unwrap();
    assert!(matches!(
        file(&root, "binary").unwrap(),
        WorkspaceResult::Preview { text: None, .. }
    ));
}
