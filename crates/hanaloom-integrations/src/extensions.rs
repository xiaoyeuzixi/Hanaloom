use hanaloom_core::{AppError, ExtensionEntry, ExtensionFile, ExtensionKind};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub mod mcp;
mod package;
pub mod skills;

#[derive(Debug, PartialEq, Eq)]
pub struct ImportedExtension {
    pub entry: ExtensionEntry,
    pub content: String,
    pub files: Vec<ExtensionFile>,
}

#[derive(Deserialize)]
struct SkillHeader {
    name: String,
    description: String,
    #[serde(default)]
    metadata: std::collections::BTreeMap<String, serde_json::Value>,
}

fn invalid(message: &str) -> AppError {
    AppError::new("invalid_package", message)
}
fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
}

pub fn import_package(kind: ExtensionKind, path: &Path) -> Result<ImportedExtension, AppError> {
    if kind != ExtensionKind::Skill {
        return Err(invalid("请选择 MCP 连接。"));
    }
    if !path.exists() {
        return Err(invalid("找不到所选文件或文件夹，请检查路径。"));
    }
    if path.is_file() && skills::is_archive(path) {
        let (manifest, files) = package::from_archive(path)?;
        return parse_package(&manifest, files);
    }
    let folder = path.is_dir();
    let path = if folder {
        skills::folder_manifest(path)?
    } else {
        path.to_owned()
    };
    if !path
        .file_name()
        .and_then(|v| v.to_str())
        .is_some_and(|v| v.eq_ignore_ascii_case("SKILL.md"))
    {
        return Err(invalid("请选择 SKILL.md 或其文件夹。"));
    }
    if folder
        && !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && package::regular(&meta))
    {
        return Err(invalid("目录内的清单需要是普通文件。"));
    }
    let raw = package::manifest(fs::File::open(&path).map_err(|_| invalid("无法打开扩展清单。"))?)?;
    let files = if folder {
        package::from_directory(&path)?
    } else {
        Vec::new()
    };
    parse_package(&raw, files)
}

fn parse_package(raw: &str, files: Vec<ExtensionFile>) -> Result<ImportedExtension, AppError> {
    let raw = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let (header, body) = raw
        .strip_prefix("---\n")
        .and_then(|r| r.split_once("\n---\n"))
        .ok_or_else(|| invalid("SKILL.md 缺少 YAML 名称、说明或正文。"))?;
    let h: SkillHeader = serde_saphyr::from_str(header)
        .map_err(|_| invalid("请核对技能的 name 和 description。"))?;
    if !slug(&h.name) {
        return Err(invalid(
            "技能 name 需使用小写英文字母、数字或连字符，最多 64 个字符。",
        ));
    }
    if h.description.trim().is_empty() || h.description.chars().count() > 1024 {
        return Err(invalid("技能 description 需填写 1 至 1024 个字符。"));
    }
    if body.trim().is_empty() {
        return Err(invalid("SKILL.md 缺少正文。"));
    }
    let mut hash = Sha256::new();
    if !files.is_empty() {
        // 已安装技能的摘要格式必须稳定，不能随产品名称变化。
        hash.update(b"hanabi-skill-bundle\0");
        hash.update((raw.len() as u64).to_le_bytes());
    }
    hash.update(raw.as_bytes());
    for file in &files {
        hash.update((file.path.len() as u64).to_le_bytes());
        hash.update(file.path.as_bytes());
        hash.update((file.bytes.len() as u64).to_le_bytes());
        hash.update(&file.bytes);
    }
    let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let version = h
        .metadata
        .get("version")
        .and_then(|v| match v {
            serde_json::Value::String(value) => Some(value.clone()),
            serde_json::Value::Number(value) => Some(value.to_string()),
            _ => None,
        })
        .filter(|v| !v.is_empty() && v.len() <= 64)
        .unwrap_or_else(|| hash[..10].into());
    Ok(ImportedExtension {
        entry: ExtensionEntry {
            id: format!("skill:{}:{hash}", h.name),
            kind: ExtensionKind::Skill,
            name: h.name,
            description: h.description,
            version,
            source_url: None,
            file_count: files.len() as u32,
            enabled: true,
            tools: vec![],
        },
        content: body.trim().into(),
        files,
    })
}
