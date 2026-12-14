use super::{ImportedExtension, import_package, invalid, package, parse_package};
use hanaloom_core::{
    AppError, ExtensionFile, ExtensionKind, LocalSkill, Member, MemberBinding, Snapshot, Store,
};
use reqwest::Url;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use package::MANIFEST_LIMIT;

pub(crate) struct SkillResources {
    name: String,
    files: Vec<ExtensionFile>,
}

pub(crate) fn selected_resources(
    store: &Store,
    state: &Snapshot,
    member: &Member,
) -> Result<Vec<SkillResources>, AppError> {
    let mut result = Vec::new();
    let mut bytes = 0;
    for MemberBinding::Skill { id } in &member.bindings {
        let Some(entry) = state
            .extensions
            .iter()
            .find(|e| e.id == *id && e.file_count > 0)
        else {
            continue;
        };
        let files = store.extension_files(entry)?;
        bytes += files.iter().map(|file| file.bytes.len()).sum::<usize>();
        if bytes > hanaloom_core::EXTENSION_BYTES_LIMIT {
            return Err(AppError::new(
                "skills_too_large",
                "本轮选择的技能附件合计超过 32 MiB。",
            ));
        }
        result.push(SkillResources {
            name: entry.name.clone(),
            files,
        });
    }
    Ok(result)
}

/// 只载入用户选中的技能。没有附件时不创建目录，没有技能时原文直接交给 CLI。
pub(crate) fn prepare_prompt(
    runs: &Path,
    member_skills: &str,
    selected: &[SkillResources],
    prompt: &str,
) -> Result<(String, Option<tempfile::TempDir>), AppError> {
    let mut hint = member_skills.trim().to_owned();
    let directory = if selected.is_empty() {
        None
    } else {
        let directory = tempfile::Builder::new()
            .prefix("skill-")
            .tempdir_in(runs)
            .map_err(|_| AppError::new("extension_files", "无法创建本轮的技能资源目录。"))?;
        for (index, skill) in selected.iter().enumerate() {
            let root = directory.path().join((index + 1).to_string());
            package::materialize(&root, &skill.files)?;
            use std::fmt::Write as _;
            let _ = write!(hint, "\n{} 的附件目录为 {}", skill.name, root.display());
        }
        Some(directory)
    };
    let prompt = if hint.is_empty() {
        prompt.to_owned()
    } else {
        format!("{hint}\n\n{prompt}")
    };
    if prompt.len() > 256 * 1024 {
        return Err(AppError::new(
            "context_limit",
            "技能和当前会话合计超过输入预算。",
        ));
    }
    Ok((prompt, directory))
}

#[cfg(test)]
mod prompt_tests {
    use super::*;
    #[test]
    fn unconfigured_prompt_is_verbatim_and_creates_no_files() {
        let runs = tempfile::tempdir().unwrap();
        let text = "  请检查这个工程。\n";
        let (body, files) = prepare_prompt(runs.path(), "", &[], text).unwrap();
        assert_eq!(body, text);
        assert!(files.is_none());
        assert_eq!(fs::read_dir(runs.path()).unwrap().count(), 0);
        assert_eq!(
            prepare_prompt(runs.path(), "", &[], &"x".repeat(256 * 1024 + 1))
                .unwrap_err()
                .code,
            "context_limit"
        );
    }
    #[test]
    fn selected_resources_have_independent_lifetimes() {
        let runs = tempfile::tempdir().unwrap();
        let selected = [SkillResources {
            name: "核对".into(),
            files: vec![ExtensionFile {
                path: "notes.md".into(),
                bytes: b"sample".to_vec(),
            }],
        }];
        let (body, files) = prepare_prompt(runs.path(), "仅核对内容", &selected, "请检查").unwrap();
        assert!(body.starts_with("仅核对内容") && body.ends_with("请检查"));
        let files = files.unwrap();
        let path = files.path().join("1/notes.md");
        assert_eq!(fs::read(&path).unwrap(), b"sample");
        let (other, dir) = prepare_prompt(runs.path(), "", &[], "其他会话").unwrap();
        assert!(dir.is_none());
        assert_eq!(other, "其他会话");
        drop(files);
        assert!(!path.exists());
    }
}

/// 仅从解析得到的永久链接读取 GitHub 文件。
#[derive(Debug, PartialEq, Eq)]
pub struct GithubSkill {
    source: Url,
    raw: Url,
}

impl GithubSkill {
    pub fn source_url(&self) -> &str {
        self.source.as_str()
    }

    pub fn parse(link: &str) -> Result<Self, AppError> {
        let invalid_link = || {
            AppError::new(
                "skill_source",
                "请粘贴 GitHub 上 SKILL.md 的永久链接，其中应包含完整的 40 位提交号。",
            )
        };
        let link = link.trim();
        if link.len() > 2048 || link.contains('\\') || link.chars().any(char::is_control) {
            return Err(invalid_link());
        }
        let link = Url::parse(link).map_err(|_| invalid_link())?;
        if link.scheme() != "https"
            || !link.username().is_empty()
            || link.password().is_some()
            || link.port().is_some()
            || link.query().is_some_and(|query| query != "plain=1")
        {
            return Err(invalid_link());
        }
        let path = link.path().strip_prefix('/').ok_or_else(invalid_link)?;
        let (owner, repository, revision, file) = match link.host_str() {
            Some("github.com") => match path.splitn(5, '/').collect::<Vec<_>>().as_slice() {
                [owner, repository, "blob", revision, file] => {
                    (*owner, *repository, *revision, *file)
                }
                _ => return Err(invalid_link()),
            },
            Some("raw.githubusercontent.com") => {
                match path.splitn(4, '/').collect::<Vec<_>>().as_slice() {
                    [owner, repository, revision, file] => (*owner, *repository, *revision, *file),
                    _ => return Err(invalid_link()),
                }
            }
            _ => return Err(invalid_link()),
        };
        let valid_name = |name: &str| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        if !valid_name(owner)
            || !valid_name(repository)
            || revision.len() != 40
            || !revision.bytes().all(|b| b.is_ascii_hexdigit())
            || !file
                .rsplit('/')
                .next()
                .is_some_and(|name| is_manifest(OsStr::new(name)))
            || file.split('/').any(str::is_empty)
            || file.to_ascii_lowercase().contains("%2f")
            || file.to_ascii_lowercase().contains("%5c")
        {
            return Err(invalid_link());
        }
        let revision = revision.to_ascii_lowercase();
        let page = Url::parse(&format!(
            "https://github.com/{owner}/{repository}/blob/{revision}/{file}"
        ))
        .map_err(|_| invalid_link())?;
        let raw = Url::parse(&format!(
            "https://raw.githubusercontent.com/{owner}/{repository}/{revision}/{file}"
        ))
        .map_err(|_| invalid_link())?;
        Ok(Self { source: page, raw })
    }

    /// 沿用本地导入的校验、内容标识及版本规则。
    pub async fn download(self) -> Result<ImportedExtension, AppError> {
        let failed = || {
            AppError::new(
                "skill_download",
                "无法从 GitHub 读取技能，请核对网络和永久链接。",
            )
        };
        let mut response = crate::http::client()?
            .get(self.raw)
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .map_err(|_| failed())?;
        if !response.status().is_success() {
            return Err(failed());
        }
        if response
            .content_length()
            .is_some_and(|len| len > MANIFEST_LIMIT as u64)
        {
            return Err(invalid("SKILL.md 超过 256 KiB。"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| failed())? {
            if bytes.len() + chunk.len() > MANIFEST_LIMIT {
                return Err(invalid("SKILL.md 超过 256 KiB。"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| invalid("技能清单不是有效 UTF-8。"))?;
        let mut skill = parse_package(text, Vec::new())?;
        skill.entry.source_url = Some(self.source.to_string());
        Ok(skill)
    }
}

pub(super) fn is_archive(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("zip") || s.eq_ignore_ascii_case("skill"))
}

fn is_manifest(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("SKILL.md"))
}

pub(super) fn folder_manifest(folder: &Path) -> Result<PathBuf, AppError> {
    let direct = folder.join("SKILL.md");
    if direct.is_file() {
        return Ok(direct);
    }
    let mut candidates = Vec::new();
    let mut to_visit = vec![(folder.to_owned(), 0)];
    let mut scanned = 0;
    while let Some((dir, depth)) = to_visit.pop() {
        for file in fs::read_dir(dir).map_err(|_| invalid("无法读取选中的技能文件夹。"))?
        {
            let file = file.map_err(|_| invalid("无法读取文件名称。"))?;
            scanned += 1;
            if scanned > 4096 {
                return Err(invalid("此目录内容较多，请直接选择技能文件夹或 SKILL.md。"));
            }
            let meta =
                fs::symlink_metadata(file.path()).map_err(|_| invalid("无法读取文件类型。"))?;
            if !package::regular(&meta) {
                continue;
            }
            if meta.is_file() && is_manifest(&file.file_name()) {
                candidates.push(file.path());
            } else if meta.is_dir()
                && depth < 3
                && !file.file_name().to_string_lossy().starts_with('.')
                && file.file_name() != "node_modules"
            {
                to_visit.push((file.path(), depth + 1));
            }
        }
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        0 => Err(invalid("所选文件夹中没有找到 SKILL.md。")),
        _ => Err(invalid(
            "此文件夹包含多个技能，请选择其中一个技能的文件夹。",
        )),
    }
}

pub fn discover() -> Result<Vec<LocalSkill>, AppError> {
    let home = crate::native::user_home()?;
    let mut roots = vec![
        (
            "Codex",
            std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("skills"),
        ),
        (
            "Claude Code",
            std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"))
                .join("skills"),
        ),
        ("共享技能", home.join(".agents/skills")),
        (
            "DeepSeek Harness",
            std::env::var_os("DSH_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".dsh"))
                .join("skills"),
        ),
    ];
    roots.push(("Codex 系统技能", roots[0].1.join(".system")));
    Ok(discover_roots(roots))
}

fn discover_roots(roots: Vec<(&str, PathBuf)>) -> Vec<LocalSkill> {
    let mut found = BTreeMap::new();
    for (source, root) in roots {
        let entries = match fs::read_dir(&root) {
            Ok(files) => files,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                let path = root.to_string_lossy().into_owned();
                found.insert(
                    path.clone(),
                    LocalSkill {
                        id: path.clone(),
                        name: format!("{source} 技能目录"),
                        path,
                        source: source.into(),
                        issue: Some("无法读取此目录，请检查访问权限。".into()),
                    },
                );
                continue;
            }
        };
        for dir in entries.flatten() {
            if dir.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = dir.path();
            if !path.join("SKILL.md").is_file() {
                continue;
            }
            let item = match import_package(ExtensionKind::Skill, &path) {
                Ok(package) => LocalSkill {
                    id: package.entry.id,
                    name: package.entry.name,
                    path: path.to_string_lossy().into(),
                    source: source.into(),
                    issue: None,
                },
                Err(e) => LocalSkill {
                    id: path.to_string_lossy().into(),
                    name: dir.file_name().to_string_lossy().into(),
                    path: path.to_string_lossy().into(),
                    source: source.into(),
                    issue: Some(e.message),
                },
            };
            found.entry(item.id.clone()).or_insert(item);
        }
    }
    let mut list: Vec<_> = found.into_values().collect();
    list.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    list
}

#[cfg(test)]
mod tests {
    use super::GithubSkill;

    #[test]
    fn github_source_is_pinned_to_one_public_manifest() {
        let sha = "0123456789012345678901234567890123456789";
        let page = format!("https://github.com/owner/repo/blob/{sha}/技能/验收 清单/SKILL.md");
        let skill = GithubSkill::parse(&format!("{page}?plain=1#L2")).unwrap();
        assert_eq!(skill.source, reqwest::Url::parse(&page).unwrap());
        assert_eq!(
            skill.raw,
            reqwest::Url::parse(&format!(
                "https://raw.githubusercontent.com/owner/repo/{sha}/技能/验收 清单/SKILL.md"
            ))
            .unwrap()
        );
        assert_eq!(GithubSkill::parse(skill.raw.as_str()).unwrap(), skill);
        for link in [
            page.replace(sha, "main"),
            page.replace(sha, &sha[..8]),
            page.replace("github.com", "another.example"),
            page.replace("https://", "http://"),
            page.replace("github.com", "user@github.com"),
            format!("{page}?token=placeholder"),
            page.replace("SKILL.md", "script.sh"),
            page.replace("清单/", "清单%2F"),
        ] {
            assert!(GithubSkill::parse(&link).is_err());
        }
    }
}
