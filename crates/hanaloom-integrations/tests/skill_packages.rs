use hanaloom_core::ExtensionKind;
use hanaloom_integrations::extensions::import_package;
use std::{fs, io::Write, path::Path};
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

const HEADER: &str = "---\nname: read-notes\ndescription: 核对笔记\nmetadata:\n  version: 2\n---\n";

fn zip_skill(path: &Path, names: &[&str], text: &str) {
    let mut archive = ZipWriter::new(fs::File::create(path).unwrap());
    for name in names {
        archive
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        archive.write_all(text.as_bytes()).unwrap();
    }
    archive.finish().unwrap();
}

#[test]
fn manifest_folder_archive_and_windows_line_endings_resolve_to_one_skill() {
    let root = tempdir().unwrap();
    let wrapped = root.path().join("download");
    let dir = wrapped.join("read-notes");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Skill.md");
    let text = format!("{HEADER}{}", "x".repeat(86_445));
    fs::write(&file, format!("\u{feff}{}", text.replace('\n', "\r\n"))).unwrap();
    let expected = import_package(ExtensionKind::Skill, &file).unwrap();
    assert_eq!(expected.entry.version, "2");
    assert_eq!(expected.content.len(), 86_445);
    assert_eq!(
        import_package(ExtensionKind::Skill, &wrapped).unwrap(),
        expected
    );
    for name in ["pack.zip", "pack.SKILL"] {
        let archive = root.path().join(name);
        zip_skill(&archive, &["download/read-notes/SKILL.md"], &text);
        assert_eq!(
            import_package(ExtensionKind::Skill, &archive).unwrap(),
            expected
        );
    }
}

#[test]
fn malformed_ambiguous_and_oversized_packages_report_the_reason() {
    let root = tempdir().unwrap();
    let archive = root.path().join("pack.zip");
    for (names, body, message) in [
        (vec!["README.md"], String::new(), "没有 SKILL.md"),
        (vec!["a/SKILL.md", "b/SKILL.md"], HEADER.into(), "多个技能"),
        (vec!["a/SKILL.md"], "普通 Markdown".into(), "缺少 YAML"),
        (
            vec!["a/SKILL.md"],
            "x".repeat(256 * 1024 + 1),
            "超过 256 KiB",
        ),
    ] {
        zip_skill(&archive, &names, &body);
        let error = import_package(ExtensionKind::Skill, &archive).unwrap_err();
        assert!(error.message.contains(message), "{}", error.message);
    }
}

#[test]
fn skill_resources_keep_binary_content_and_pin_the_member_version() {
    let root = tempdir().unwrap();
    let folder = root.path().join("read-notes");
    fs::create_dir_all(folder.join("assets")).unwrap();
    let text = format!("{HEADER}查看 assets/sample.bin。");
    let bytes = [0, 1, 255];
    fs::write(folder.join("SKILL.md"), &text).unwrap();
    fs::write(folder.join("assets/sample.bin"), bytes).unwrap();
    fs::write(folder.join(".ENV.local"), "local config").unwrap();
    let imported = import_package(ExtensionKind::Skill, &folder).unwrap();
    assert_eq!(imported.entry.file_count, 1);
    assert_eq!(imported.files[0].path, "assets/sample.bin");
    assert_eq!(imported.files[0].bytes, bytes);
    let archive = root.path().join("bundle.skill");
    let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
    for (name, data) in [
        ("wrapped/assets/sample.bin", bytes.as_slice()),
        ("wrapped/SKILL.md", text.as_bytes()),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
    assert_eq!(
        import_package(ExtensionKind::Skill, &archive).unwrap(),
        imported
    );
    fs::write(folder.join("assets/sample.bin"), [1, 1, 255]).unwrap();
    let changed = import_package(ExtensionKind::Skill, &folder).unwrap();
    assert_ne!(imported.entry.id, changed.entry.id);
    assert!(
        import_package(ExtensionKind::Skill, &folder.join("SKILL.md"))
            .unwrap()
            .files
            .is_empty()
    );
}
