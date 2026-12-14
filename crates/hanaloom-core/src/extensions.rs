use crate::{
    AppError, Member, Snapshot, Store,
    storage::{commit_snapshot, storage_error},
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use ts_rs::TS;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS extension_contents(id TEXT PRIMARY KEY, payload TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS extension_files(
    extension_id TEXT NOT NULL, path TEXT NOT NULL, body BLOB NOT NULL,
    PRIMARY KEY(extension_id,path)
);
CREATE TRIGGER IF NOT EXISTS extension_files_removed AFTER DELETE ON extension_contents
BEGIN DELETE FROM extension_files WHERE extension_id=OLD.id; END;";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionKind {
    Skill,
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MemberBinding {
    Skill { id: String },
}
impl MemberBinding {
    pub fn id(&self) -> &str {
        match self {
            Self::Skill { id } => id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionTool {
    pub name: String,
    pub description: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionEntry {
    pub id: String,
    pub kind: ExtensionKind,
    pub name: String,
    pub description: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub file_count: u32,
    pub enabled: bool,
    pub tools: Vec<ExtensionTool>,
}

pub const EXTENSION_FILE_LIMIT: usize = 8 * 1024 * 1024;
pub const EXTENSION_BYTES_LIMIT: usize = 32 * 1024 * 1024;
pub const EXTENSION_FILE_COUNT: usize = 512;

#[derive(Debug, PartialEq, Eq)]
pub struct ExtensionFile {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// 包内路径使用可移植的相对格式。在 Windows 上拒绝设备名、数据流和别名拼写。
pub fn extension_path_valid(path: &str) -> bool {
    path.len() <= 260
        && path.split('/').all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            let device = matches!(
                stem.trim_end(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(
                    &stem[3..],
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                ));
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !device
                && !part
                    .chars()
                    .any(|c| c.is_control() || r#"\:*?"<>|"#.contains(c))
        })
}

pub fn validate_extension_files(files: &[ExtensionFile]) -> Result<(), AppError> {
    let mut paths = HashSet::new();
    let mut bytes = 0_usize;
    for file in files {
        bytes = bytes.saturating_add(file.bytes.len());
        if !extension_path_valid(&file.path)
            || !paths.insert(file.path.to_lowercase())
            || file.bytes.len() > EXTENSION_FILE_LIMIT
            || bytes > EXTENSION_BYTES_LIMIT
            || files.len() > EXTENSION_FILE_COUNT
        {
            return Err(AppError::new(
                "extension_files",
                "包内文件路径、数量或大小超出支持范围。",
            ));
        }
    }
    for path in &paths {
        let mut parent = path.as_str();
        while let Some((directory, _)) = parent.rsplit_once('/') {
            if paths.contains(directory) {
                return Err(AppError::new(
                    "extension_files",
                    "同一路径同时声明了文件和目录。",
                ));
            }
            parent = directory;
        }
    }
    Ok(())
}

/// 本机发现结果仅供设置页使用，原始路径不进入应用快照。
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LocalSkill {
    pub id: String,
    pub name: String,
    pub path: String,
    pub source: String,
    pub issue: Option<String>,
}

impl Store {
    /// 安装内容与公开目录一起提交，连接密码由系统凭据库保管。
    pub fn install_extension(
        &mut self,
        entry: ExtensionEntry,
        payload: &str,
    ) -> Result<Snapshot, AppError> {
        self.install_extension_files(entry, payload, &[])
    }

    pub fn install_extension_files(
        &mut self,
        mut entry: ExtensionEntry,
        payload: &str,
        files: &[ExtensionFile],
    ) -> Result<Snapshot, AppError> {
        validate_extension_files(files)?;
        entry.file_count = files.len() as u32;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::snapshot_from(&tx)?;
        if let Some(old) = state.extensions.iter_mut().find(|e| e.id == entry.id) {
            let saved: String = tx.query_row(
                "SELECT payload FROM extension_contents WHERE id=?1",
                [&old.id],
                |r| r.get(0),
            )?;
            let mut sorted: Vec<_> = files.iter().collect();
            sorted.sort_unstable_by(|a, b| a.path.cmp(&b.path));
            if saved == payload
                && old.kind == entry.kind
                && old.version == entry.version
                && old.file_count == entry.file_count
                && (files.is_empty() || read_files(&tx, &entry.id)?.iter().eq(sorted))
            {
                // 为此前从本机导入的相同内容补记固定来源，保留启停状态及成员的内容标识。
                if old.source_url.is_none() && entry.source_url.is_some() {
                    old.source_url = entry.source_url;
                    commit_snapshot(&tx, &mut state, "extension.source_recorded")?;
                    tx.commit()?;
                }
                return Ok(state);
            }
            return Err(AppError::new(
                "extension_version",
                "此标识和版本已有不同内容，请更新版本后安装。",
            ));
        }
        // 新安装按内容标识合并，打开文件选择器期间的无关设置变化不会丢弃这次安装。
        if entry.kind == ExtensionKind::Mcp
            && state
                .extensions
                .iter()
                .any(|e| e.kind == entry.kind && e.name == entry.name)
        {
            return Err(AppError::new("mcp_duplicate", "已有同名服务，请更换名称。"));
        }
        if entry.name.trim().is_empty()
            || entry.name.chars().count() > 100
            || entry.id.len() > 200
            || payload.len() > 512 * 1024
        {
            return Err(AppError::new(
                "invalid_extension",
                "名称或内容超过支持范围。",
            ));
        }
        tx.execute(
            "INSERT INTO extension_contents(id,payload) VALUES(?1,?2)",
            params![entry.id, payload],
        )?;
        for file in files {
            tx.execute(
                "INSERT INTO extension_files(extension_id,path,body) VALUES(?1,?2,?3)",
                params![entry.id, file.path, file.bytes],
            )?;
        }
        state.extensions.push(entry);
        commit_snapshot(&tx, &mut state, "extension.installed")?;
        tx.commit()?;
        Ok(state)
    }

    pub fn extension_content(&self, id: &str) -> Result<String, AppError> {
        self.connection
            .query_row(
                "SELECT payload FROM extension_contents WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new("extension_missing", "此项已移除，请重新选择。"))
    }

    /// 列举与实际调用都会重新核对版本，停用后不沿用成员启动时的工具清单。
    pub fn enabled_mcp_extensions(&mut self) -> Result<Vec<ExtensionEntry>, AppError> {
        Ok(self
            .dispatch_snapshot()?
            .extensions
            .iter()
            .filter(|entry| entry.kind == ExtensionKind::Mcp && entry.enabled)
            .cloned()
            .collect())
    }

    pub fn extension_files(&self, entry: &ExtensionEntry) -> Result<Vec<ExtensionFile>, AppError> {
        if entry.file_count == 0 {
            return Ok(Vec::new());
        }
        let files = read_files(&self.connection, &entry.id)?;
        if files.len() != entry.file_count as usize {
            return Err(AppError::new(
                "extension_files",
                "扩展包文件不完整，请重新导入。",
            ));
        }
        Ok(files)
    }

    /// 停用和移除均保留历史成员快照，再次运行前校验当前选择。
    pub fn change_extension(
        &mut self,
        revision: u32,
        id: &str,
        enabled: Option<bool>,
    ) -> Result<Snapshot, AppError> {
        self.edit_extensions(revision, |entries, tx| {
            let index = entries
                .iter()
                .position(|e| e.id == id)
                .ok_or_else(|| AppError::new("extension_missing", "此项已移除。"))?;
            if let Some(on) = enabled {
                if entries[index].enabled == on {
                    return Ok(false);
                }
                entries[index].enabled = on;
            } else {
                entries.remove(index);
                tx.execute("DELETE FROM extension_contents WHERE id=?1", [id])?;
            }
            Ok(true)
        })
    }

    /// 按安装版本的标识整批移除技能，保留成员绑定和原始来源文件。
    pub fn remove_skills(&mut self, revision: u32, ids: &[String]) -> Result<Snapshot, AppError> {
        let selected: HashSet<_> = ids.iter().collect();
        if ids.is_empty() || selected.len() != ids.len() {
            return Err(AppError::new("invalid_selection", "请选择不重复的技能。"));
        }
        self.edit_extensions(revision, |entries, tx| {
            let before = entries.len();
            entries.retain(|e| e.kind != ExtensionKind::Skill || !selected.contains(&e.id));
            if before - entries.len() != ids.len() {
                return Err(AppError::new(
                    "extension_missing",
                    "所选项目中有未安装的技能或其他类型，未移除任何技能，请重新选择。",
                ));
            }
            let mut delete = tx.prepare("DELETE FROM extension_contents WHERE id=?1")?;
            for id in ids {
                delete.execute([id])?;
            }
            Ok(true)
        })
    }

    fn edit_extensions(
        &mut self,
        revision: u32,
        edit: impl FnOnce(&mut Vec<ExtensionEntry>, &Transaction<'_>) -> Result<bool, AppError>,
    ) -> Result<Snapshot, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::snapshot_from(&tx)?;
        if state.revision != revision {
            return Err(stale());
        }
        if !edit(&mut state.extensions, &tx)? {
            return Ok(state);
        }
        commit_snapshot(&tx, &mut state, "extension.changed")?;
        tx.commit()?;
        Ok(state)
    }

    pub fn member_skill_text(&self, state: &Snapshot, member: &Member) -> Result<String, AppError> {
        validate_bindings(state, member)?;
        let mut text = String::new();
        for MemberBinding::Skill { id } in &member.bindings {
            let entry = state
                .extensions
                .iter()
                .find(|e| e.id == *id)
                .ok_or_else(missing)?;
            let body = self.extension_content(id)?;
            text.push_str(&format!(
                "\n\n【技能 · {} · {}】\n{}",
                entry.name, entry.version, body
            ));
            if text.len() > 256 * 1024 {
                return Err(AppError::new(
                    "skills_too_long",
                    "所选技能正文合计超过 256 KiB，请减少本次选择。",
                ));
            }
        }
        Ok(text)
    }
}

fn read_files(db: &rusqlite::Connection, id: &str) -> Result<Vec<ExtensionFile>, AppError> {
    let mut query =
        db.prepare("SELECT path,body FROM extension_files WHERE extension_id=?1 ORDER BY path")?;
    query
        .query_map([id], |row| {
            Ok(ExtensionFile {
                path: row.get(0)?,
                bytes: row.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()
        .map_err(storage_error)
}

fn stale() -> AppError {
    AppError::new("conflict", "设置已更新，请核对后重试。")
}
fn missing() -> AppError {
    AppError::new(
        "extension_unavailable",
        "成员选择的技能已停用或移除，请在成员设置中调整。",
    )
}

pub fn validate_bindings(state: &Snapshot, member: &Member) -> Result<(), AppError> {
    if !state.desktop_tools.hanaloom_tools {
        return Ok(());
    }
    let mut ids = HashSet::new();
    for MemberBinding::Skill { id } in &member.bindings {
        if !ids.insert(id) {
            return Err(AppError::new("duplicate_binding", "同一技能不能重复选择。"));
        }
        if !state
            .extensions
            .iter()
            .any(|e| e.kind == ExtensionKind::Skill && e.enabled && e.id == *id)
        {
            return Err(missing());
        }
    }
    Ok(())
}
