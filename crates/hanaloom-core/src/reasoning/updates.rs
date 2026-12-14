use super::{PRESET_VERSION, ReasoningPreset, reasoning_presets};
use crate::storage::{commit_snapshot, storage_error};
use crate::{AppError, Snapshot, Store};
use chrono::NaiveDate;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;
use ts_rs::TS;

pub const CATALOG_BYTES: usize = 512 * 1024;

pub fn bundled_preset_catalog() -> &'static PresetPackage {
    static CATALOG: LazyLock<PresetPackage> = LazyLock::new(|| {
        let package =
            PresetPackage::decode(include_bytes!("../../../../catalog/model-presets.json"))
                .expect("内置模型预设格式错误");
        assert_eq!(package.version, PRESET_VERSION, "内置模型目录版本不一致");
        package
    });
    &CATALOG
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresetPackage {
    pub schema: u16,
    pub version: String,
    pub presets: Vec<ReasoningPreset>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPreview {
    pub version: String,
    pub digest: String,
    pub available: bool,
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

fn invalid() -> AppError {
    AppError::new(
        "invalid_catalog",
        "预设目录的格式、型号或来源无效，当前目录仍可使用。",
    )
}

fn version_key(version: &str) -> Result<(NaiveDate, u32), AppError> {
    let (date, sequence) = version.split_once('.').ok_or_else(invalid)?;
    if date.len() != 10
        || sequence.starts_with('0')
        || !sequence.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid());
    }
    Ok((
        date.parse().map_err(|_| invalid())?,
        sequence.parse().map_err(|_| invalid())?,
    ))
}

fn https_source(value: &str) -> bool {
    value.len() <= 2048
        && url::Url::parse(value).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
        })
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._/:".contains(&b))
}

fn valid_release(date: &str, checked: NaiveDate) -> bool {
    // 来源精度可能只到月。不得从模型名称、知识截止日或目录版本推断发布年份。
    if !date.starts_with("2026-") {
        return false;
    }
    let parsed = match date.len() {
        7 => format!("{date}-01").parse::<NaiveDate>(),
        10 => date.parse(),
        _ => return false,
    };
    parsed.is_ok_and(|d| d <= checked && d.to_string().starts_with(date))
}

impl PresetPackage {
    pub fn decode(data: &[u8]) -> Result<Self, AppError> {
        if data.len() > CATALOG_BYTES {
            return Err(invalid());
        }
        let pkg: Self = serde_json::from_slice(data).map_err(|_| invalid())?;
        pkg.validate()?;
        Ok(pkg)
    }

    fn validate(&self) -> Result<(), AppError> {
        let (published, _) = version_key(&self.version)?;
        if self.schema != 1 || self.presets.is_empty() || self.presets.len() > 2048 {
            return Err(invalid());
        }
        let mut ids = HashSet::new();
        let mut models = HashSet::new();
        let mut aliases = HashSet::new();
        for p in &self.presets {
            let mut names = p.models.iter().chain(&p.official_aliases).chain(&p.hints);
            let checked = p.checked_at.parse::<NaiveDate>().map_err(|_| invalid())?;
            if !valid_id(&p.id)
                || !ids.insert(&p.id)
                || checked > published
                || !p
                    .release_date
                    .as_deref()
                    .is_some_and(|s| valid_release(s, checked))
                || p.protocols.is_empty()
                || !p.models.contains(&p.id)
                || !names.all(|s| valid_id(s))
                || !https_source(&p.source_url)
                || p.spec_url.as_deref().is_some_and(|s| !https_source(s))
                || p.context_catalog_url
                    .as_deref()
                    .is_some_and(|s| !https_source(s))
                || p.default_effort
                    .as_ref()
                    .is_some_and(|e| !p.efforts.contains(e))
                || p.context_window.is_some_and(|n| n == 0)
                || p.codex_default_context.is_some_and(|n| n == 0)
                || p.context_label
                    .iter()
                    .chain(&p.output_limit)
                    .any(|s| s.is_empty() || s.len() > 120 || s.chars().any(char::is_control))
                || (!p.official_aliases.is_empty() && p.official_host.is_none())
                || p.official_host.as_deref().is_some_and(|host| {
                    url::Host::parse(host)
                        .ok()
                        .is_none_or(|h| h.to_string() != host)
                })
            {
                return Err(invalid());
            }
            for protocol in &p.protocols {
                if !p.models.iter().all(|id| models.insert((protocol, id)))
                    || !p
                        .official_aliases
                        .iter()
                        .all(|name| aliases.insert((protocol, &p.official_host, name)))
                {
                    return Err(invalid());
                }
            }
        }
        if aliases
            .iter()
            .any(|(protocol, _, name)| models.contains(&(*protocol, *name)))
        {
            return Err(invalid());
        }
        // 上一版以规范 JSON 存储。限制规范化后的大小，确保每个可安装包都能回退。
        if serde_json::to_vec(self).map_err(|_| invalid())?.len() > CATALOG_BYTES {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn preview(&self, state: &Snapshot) -> Result<CatalogPreview, AppError> {
        let current = state.catalog_entries();
        let before: BTreeMap<_, _> = current.iter().map(|p| (&p.id, p)).collect();
        let after: BTreeMap<_, _> = self.presets.iter().map(|p| (&p.id, p)).collect();
        let latest = version_key(&self.version)?;
        let active = version_key(state.catalog_version())?;
        if latest < active || (latest == active && before != after) {
            return Err(AppError::new(
                "catalog_version",
                "更新源提供了旧版本或同版本的不同内容，已保留当前目录。",
            ));
        }
        let canonical = serde_json::to_vec(self).map_err(|_| invalid())?;
        Ok(CatalogPreview {
            version: self.version.clone(),
            digest: Sha256::digest(canonical)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            available: latest > active,
            added: after
                .keys()
                .filter(|id| !before.contains_key(**id))
                .map(|id| (*id).clone())
                .collect(),
            changed: after
                .iter()
                .filter(|(id, p)| before.get(*id).is_some_and(|old| old != *p))
                .map(|(id, _)| (*id).clone())
                .collect(),
            removed: before
                .keys()
                .filter(|id| !after.contains_key(**id))
                .map(|id| (*id).clone())
                .collect(),
        })
    }
}

impl Snapshot {
    pub fn catalog_entries(&self) -> &[ReasoningPreset] {
        self.preset_catalog
            .as_ref()
            .map_or_else(|| reasoning_presets() as &[_], |p| p.presets.as_slice())
    }
    pub fn catalog_version(&self) -> &str {
        self.preset_catalog
            .as_ref()
            .map_or(PRESET_VERSION, |p| p.version.as_str())
    }
}

fn previous_catalog(db: &Connection, expected: &str) -> Result<Option<PresetPackage>, AppError> {
    let payload: Option<String> = db
        .query_row(
            "SELECT payload FROM previous_preset_catalog WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(payload
        .and_then(|s| PresetPackage::decode(s.as_bytes()).ok())
        .filter(|p| p.version == expected))
}

impl Store {
    /// 已独立更新的旧目录在升级时保存为回退版本。用户主动回退后保留其选择。
    pub fn adopt_bundled_catalog(&mut self) -> Result<(), AppError> {
        let tx = self.connection.transaction()?;
        let mut state = Self::snapshot_from(&tx)?;
        let bundled = bundled_preset_catalog();
        let reset = state
            .preset_catalog
            .as_ref()
            .is_some_and(|p| p.validate().is_err());
        if reset {
            // 旧目录无法证明发布年份时，改用内置版，保留用户配置和历史记录。
            state.preset_catalog = None;
        } else if state.preset_catalog.is_some()
            && state.previous_catalog_version.is_some()
            && version_key(&bundled.version)? > version_key(state.catalog_version())?
        {
            let review = bundled.preview(&state)?;
            tx.commit()?;
            self.change_preset_catalog(state.revision, Some((bundled.clone(), review.digest)))?;
            return Ok(());
        }
        if let Some(version) = &state.previous_catalog_version
            && previous_catalog(&tx, version)?.is_none()
        {
            state.previous_catalog_version = None;
            tx.execute("DELETE FROM previous_preset_catalog WHERE id=1", [])?;
        } else if !reset {
            return Ok(());
        }
        commit_snapshot(&tx, &mut state, "model.catalog.changed")?;
        tx.commit()?;
        Ok(())
    }

    /// 上一版与活动目录在同一事务内切换。回退使用本机保存的内容，兼容首次从内置版升级。
    pub fn change_preset_catalog(
        &mut self,
        expected_revision: u32,
        update: Option<(PresetPackage, String)>,
    ) -> Result<Snapshot, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = Self::snapshot_from(&tx)?;
        if state.revision != expected_revision {
            return Err(AppError::new(
                "conflict",
                "设置已更新，请使用当前版本重新操作。",
            ));
        }
        if let Some((candidate, digest)) = update {
            candidate.validate()?;
            let review = candidate.preview(&state)?;
            if review.digest != digest {
                return Err(AppError::new(
                    "catalog_changed",
                    "目录已更新，请重新检查差异。",
                ));
            }
            if !review.available {
                return Ok(state);
            }
            let previous = PresetPackage {
                schema: 1,
                version: state.catalog_version().into(),
                presets: state.catalog_entries().to_vec(),
            };
            tx.execute(
                "INSERT OR REPLACE INTO previous_preset_catalog VALUES (1, ?1)",
                [serde_json::to_string(&previous).map_err(storage_error)?],
            )?;
            state.previous_catalog_version = Some(previous.version);
            // 内置版本由应用供应，快照只保存独立安装的目录。
            state.preset_catalog = (&candidate != bundled_preset_catalog()).then_some(candidate);
        } else {
            let expected = state
                .previous_catalog_version
                .as_ref()
                .ok_or_else(|| AppError::new("no_previous_catalog", "当前没有可回退的目录。"))?;
            let previous = previous_catalog(&tx, expected)?.ok_or_else(invalid)?;
            state.preset_catalog = (previous.version != PRESET_VERSION
                || previous.presets != reasoning_presets())
            .then_some(previous);
            state.previous_catalog_version = None;
            tx.execute("DELETE FROM previous_preset_catalog WHERE id=1", [])?;
        }
        commit_snapshot(&tx, &mut state, "model.catalog.changed")?;
        tx.commit()?;
        Ok(state)
    }
}
