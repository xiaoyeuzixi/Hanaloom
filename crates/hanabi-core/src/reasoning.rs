use crate::{
    ApiProtocol, AppError, ModelCapabilities, ModelEntry, ModelSettings, Provider, ReasoningEffort,
    Snapshot,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{LazyLock, OnceLock};
use ts_rs::TS;

mod updates;
pub use updates::*;

pub const PRESET_VERSION: &str = "2026-12-15.1";

/// 原始单位和明确公布的 token 数分别保留，不能把输出上限写成请求默认值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningPreset {
    pub id: String,
    pub models: Vec<String>,
    pub protocols: Vec<ApiProtocol>,
    pub efforts: Vec<ReasoningEffort>,
    pub source_url: String,
    pub checked_at: String,
    /// 历史用量快照可能缺少发布日期，供新匹配使用的目录必须提供。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub release_date: Option<String>,
    pub spec_url: Option<String>,
    pub official_host: Option<String>,
    #[serde(default)]
    pub official_aliases: Vec<String>,
    #[serde(default)]
    pub hints: Vec<String>,
    pub context_window: Option<u32>,
    pub context_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_catalog_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_default_context: Option<u32>,
    pub output_limit: Option<String>,
    pub image_input: Option<bool>,
    pub default_effort: Option<ReasoningEffort>,
}

pub fn reasoning_presets() -> &'static [ReasoningPreset] {
    &bundled_preset_catalog().presets
}

pub fn reasoning_preset(model: &str, protocol: &ApiProtocol) -> Option<&'static ReasoningPreset> {
    let lookup = |name: &str| {
        named(reasoning_presets(), name, None)
            .find(|p| p.protocols.contains(protocol) && p.models.iter().any(|id| id == name))
    };
    lookup(model).or_else(|| base_model(model).and_then(lookup))
}

type Names<'a> = HashMap<String, Vec<&'a ReasoningPreset>>;

fn index_names(entries: &[ReasoningPreset]) -> Names<'_> {
    let mut names = Names::with_capacity(entries.len());
    for p in entries {
        for id in p.models.iter().chain(&p.official_aliases).chain(&p.hints) {
            for key in [id.clone(), id.to_ascii_lowercase()] {
                let group = names.entry(key).or_default();
                if group.last().is_none_or(|last| !std::ptr::eq(*last, p)) {
                    group.push(p);
                }
            }
        }
    }
    names
}

/// 只有内置目录可在不同快照间共享索引。小批独立目录直接查找，避免一次性建表。
fn named<'a>(
    entries: &'a [ReasoningPreset],
    name: &str,
    index: Option<&'a Names<'_>>,
) -> impl Iterator<Item = &'a ReasoningPreset> + Clone + use<'a> {
    static NAMES: LazyLock<Names> = LazyLock::new(|| index_names(reasoning_presets()));
    let index = index.or_else(|| std::ptr::eq(entries, reasoning_presets()).then(|| &*NAMES));
    let (all, group) = if let Some(index) = index {
        (&[][..], index.get(name))
    } else {
        (entries, None)
    };
    all.iter().chain(group.into_iter().flatten().copied())
}

fn by_id<'a>(
    entries: &'a [ReasoningPreset],
    id: &str,
    protocol: &ApiProtocol,
) -> Option<&'a ReasoningPreset> {
    named(entries, id, None).find(|p| p.id == id && p.protocols.contains(protocol))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PresetOrigin {
    Manual,
    OfficialAlias,
    Exact,
    PrefixRule,
    Normalized,
    BaseModel,
    ContextOnly,
    Suggested,
    Conflict,
    Unknown,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PresetMatch {
    pub origin: PresetOrigin,
    pub preset_id: Option<String>,
    pub candidates: Vec<String>,
}

impl PresetMatch {
    fn selected(preset: &ReasoningPreset, origin: PresetOrigin) -> Self {
        Self {
            origin,
            preset_id: Some(preset.id.clone()),
            candidates: vec![],
        }
    }
    pub fn definition<'a>(&self, entries: &'a [ReasoningPreset]) -> Option<&'a ReasoningPreset> {
        self.preset_id
            .as_deref()
            .and_then(|id| named(entries, id, None).find(|p| p.id == id))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelPresetMatch {
    pub current: PresetMatch,
    /// 编辑已有绑定时，预览移除这条绑定及其前缀规则后的结果。
    pub automatic: Option<PresetMatch>,
}

pub type PresetIndex = BTreeMap<String, BTreeMap<String, ModelPresetMatch>>;

/// 手动前缀规则按完整型号比较，不把用户绑定扩展到其他快照。
fn alias_name(id: &str) -> Option<String> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i-u)\A(?:[a-z0-9][a-z0-9._-]{0,47}[/:]){0,6}(?:(?:cn|us|eu|hk|sg)[_.-])?([a-z0-9][a-z0-9._-]{0,255})\z",
    ).expect("内置模型别名规则无效")
    });
    (id.len() <= 512)
        .then(|| NAME.captures(id))??
        .get(1)
        .map(|m| m.as_str().to_ascii_lowercase())
}

/// 只剥离末尾的快照标记，不截断代际、档位或能力名称。显式年份须与目录一致。
fn base_model(name: &str) -> Option<&str> {
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u)[_-](?:(?:2026)?([0-9]{2})([0-9]{2})|2026[-_]([0-9]{2})[-_]([0-9]{2}))\z")
            .unwrap()
    });
    if let Some(base) = name.strip_suffix("-latest") {
        return Some(base);
    }
    // 型号自身也可能以年份结尾，不能把它与后加的四位月日拼在一起。
    let (suffix, [month, day]) = DATE.captures(name)?.extract();
    chrono::NaiveDate::from_ymd_opt(2026, month.parse().ok()?, day.parse().ok()?)?;
    name.strip_suffix(suffix)
}

pub(crate) fn validate_binding(
    setting: &ModelSettings,
    protocol: &ApiProtocol,
    entries: &[ReasoningPreset],
) -> Result<(), AppError> {
    if setting
        .preset_id
        .as_ref()
        .is_some_and(|id| by_id(entries, id, protocol).is_none())
    {
        return Err(AppError::new(
            "preset_unavailable",
            "请选择与当前服务协议兼容的预设。",
        ));
    }
    if setting.match_prefix_aliases == Some(true)
        && (setting.preset_id.is_none() || alias_name(&setting.model_id).is_none())
    {
        return Err(AppError::new(
            "preset_rule",
            "请先为带标准型号名称的请求 ID 选定预设。",
        ));
    }
    Ok(())
}

pub struct PresetMatcher<'a> {
    entries: &'a [ReasoningPreset],
    names: OnceLock<Names<'a>>,
    protocol: &'a ApiProtocol,
    host: Option<String>,
    settings: BTreeMap<&'a str, &'a ModelSettings>,
    aliases: BTreeMap<String, Vec<(&'a str, &'a str)>>,
}

impl<'a> PresetMatcher<'a> {
    pub fn native(protocol: &'a ApiProtocol, entries: &'a [ReasoningPreset]) -> Self {
        Self {
            entries,
            names: OnceLock::new(),
            protocol,
            host: None,
            settings: BTreeMap::new(),
            aliases: BTreeMap::new(),
        }
    }

    pub fn new(
        provider: &'a Provider,
        settings: &'a [ModelSettings],
        entries: &'a [ReasoningPreset],
    ) -> Self {
        Self::for_service(
            &provider.protocol,
            &provider.base_url,
            &provider.id,
            settings,
            entries,
        )
    }

    pub fn for_service(
        protocol: &'a ApiProtocol,
        endpoint: &str,
        service_id: &str,
        settings: &'a [ModelSettings],
        entries: &'a [ReasoningPreset],
    ) -> Self {
        let host = url::Url::parse(endpoint)
            .ok()
            .filter(|u| {
                u.scheme() == "https"
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.port().is_none()
                    && u.query().is_none()
                    && u.fragment().is_none()
                    && match protocol {
                        ApiProtocol::Anthropic => matches!(
                            u.path().trim_end_matches('/'),
                            "/anthropic" | "/anthropic/v1"
                        ),
                        _ => matches!(u.path().trim_end_matches('/'), "" | "/v1"),
                    }
            })
            .and_then(|u| u.host_str().map(str::to_owned));
        let mut matcher = Self {
            host,
            ..Self::native(protocol, entries)
        };
        for s in settings.iter().filter(|s| s.provider_id == service_id) {
            matcher.settings.insert(&s.model_id, s);
            if s.match_prefix_aliases == Some(true)
                && let Some(id) = s.preset_id.as_deref()
                && by_id(entries, id, matcher.protocol).is_some()
                && let Some(key) = alias_name(&s.model_id)
            {
                matcher
                    .aliases
                    .entry(key)
                    .or_default()
                    .push((&s.model_id, id));
            }
        }
        matcher
    }

    pub fn resolve(&self, model: &str) -> PresetMatch {
        use PresetOrigin::*;
        if let Some(id) = self
            .settings
            .get(model)
            .and_then(|s| s.preset_id.as_deref())
        {
            return by_id(self.entries, id, self.protocol).map_or(
                PresetMatch {
                    origin: Unavailable,
                    preset_id: None,
                    candidates: vec![],
                },
                |p| PresetMatch::selected(p, Manual),
            );
        }
        self.automatic(model)
    }

    fn automatic(&self, model: &str) -> PresetMatch {
        use PresetOrigin::*;
        let mut raw = named(self.entries, model, self.names.get());
        if let Some(p) = raw.clone().find(|p| {
            p.protocols.contains(self.protocol)
                && p.official_host.is_some()
                && p.official_host == self.host
                && p.official_aliases.iter().any(|a| a == model)
        }) {
            return PresetMatch::selected(p, OfficialAlias);
        }
        if let Some(p) = raw
            .find(|p| p.protocols.contains(self.protocol) && p.models.iter().any(|id| id == model))
        {
            return PresetMatch::selected(p, Exact);
        }
        let name = alias_name(model);
        if let Some(rules) = name.as_ref().and_then(|key| self.aliases.get(key)) {
            let ids: BTreeSet<_> = rules
                .iter()
                .filter(|(source, _)| *source != model)
                .map(|(_, id)| *id)
                .collect();
            if ids.len() == 1 {
                return PresetMatch {
                    origin: PrefixRule,
                    preset_id: ids.first().map(|id| (*id).to_owned()),
                    candidates: vec![],
                };
            }
            if ids.len() > 1 {
                return PresetMatch {
                    origin: Conflict,
                    preset_id: None,
                    candidates: ids.into_iter().map(str::to_owned).collect(),
                };
            }
        }
        let full = self.match_name(model, name.as_deref(), Normalized);
        if full.origin == Unknown
            && let Some(base) = name.as_deref().and_then(base_model)
        {
            return self.match_name(base, Some(base), BaseModel);
        }
        full
    }

    fn match_name(&self, model: &str, name: Option<&str>, origin: PresetOrigin) -> PresetMatch {
        use PresetOrigin::*;
        let normalized = named(self.entries, name.unwrap_or(model), self.names.get());
        let eligible = || {
            normalized
                .clone()
                .filter(|p| p.protocols.contains(self.protocol))
        };
        if let Some(name) = name {
            let mut matches =
                eligible().filter(|p| p.models.iter().any(|id| id.eq_ignore_ascii_case(name)));
            if let Some(preset) = matches.next() {
                if let Some(other) = matches.next() {
                    let candidates = [preset, other]
                        .into_iter()
                        .chain(matches)
                        .map(|p| p.id.clone())
                        .collect();
                    return PresetMatch {
                        origin: Conflict,
                        preset_id: None,
                        candidates,
                    };
                }
                return PresetMatch::selected(preset, origin);
            }
        }
        // 兼容网关可能使用另一协议。规范型号一致时可参考窗口，调用参数仍按实际协议选择。
        let raw = named(self.entries, model, self.names.get());
        let extra = (name.is_some_and(|s| s != model)
            && (self.names.get().is_some() || std::ptr::eq(self.entries, reasoning_presets())))
        .then(|| normalized.clone());
        let mut context_matches = raw.chain(extra.into_iter().flatten()).filter(|preset| {
            (preset.context_window.is_some() || preset.context_label.is_some())
                && preset
                    .models
                    .iter()
                    .any(|id| id == model || name.is_some_and(|name| id.eq_ignore_ascii_case(name)))
        });
        if let Some(preset) = context_matches.next()
            && context_matches.all(|other| std::ptr::eq(other, preset))
        {
            return PresetMatch::selected(preset, ContextOnly);
        }
        let candidates: Vec<_> = eligible()
            .filter(|p| {
                p.models
                    .iter()
                    .chain(&p.official_aliases)
                    .chain(&p.hints)
                    .any(|s| Some(s.as_str()) == name)
            })
            .map(|p| p.id.clone())
            .collect();
        PresetMatch {
            origin: if candidates.is_empty() {
                Unknown
            } else {
                Suggested
            },
            preset_id: None,
            candidates,
        }
    }

    pub fn project(&self, models: &[ModelEntry]) -> BTreeMap<String, ModelPresetMatch> {
        if models.len() >= 64 && !std::ptr::eq(self.entries, reasoning_presets()) {
            self.names.get_or_init(|| index_names(self.entries));
        }
        models
            .iter()
            .filter_map(|m| {
                let current = self.resolve(&m.id);
                let automatic = matches!(
                    current.origin,
                    PresetOrigin::Manual | PresetOrigin::Unavailable
                )
                .then(|| self.automatic(&m.id));
                (current.origin != PresetOrigin::Unknown)
                    .then(|| (m.id.clone(), ModelPresetMatch { current, automatic }))
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CapabilitySource {
    User,
    Provider,
    Official,
    Catalog,
}

/// 固定准备 CLI 时能确定的设置。历史记录直接读取此快照，旧行保留缺失状态。
#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RunModelPreset {
    pub version: String,
    pub origin: PresetOrigin,
    pub definition: Option<Box<ReasoningPreset>>,
    pub candidates: Vec<String>,
    pub context_window: Option<u32>,
    pub context_source: Option<CapabilitySource>,
    pub image_input: Option<bool>,
    pub image_source: Option<CapabilitySource>,
    pub output_limit: Option<String>,
    pub output_source: Option<CapabilitySource>,
}

fn capability<T>(
    user: Option<T>,
    provider: Option<T>,
    official: Option<T>,
) -> (Option<T>, Option<CapabilitySource>) {
    [
        (user, CapabilitySource::User),
        (provider, CapabilitySource::Provider),
        (official, CapabilitySource::Official),
    ]
    .into_iter()
    .find_map(|(v, s)| v.map(|v| (Some(v), Some(s))))
    .unwrap_or((None, None))
}

impl RunModelPreset {
    pub fn build(
        state: &Snapshot,
        matched: PresetMatch,
        setting: Option<&ModelSettings>,
        caps: Option<&ModelCapabilities>,
    ) -> Self {
        let preset = matched.definition(state.catalog_entries());
        let protocol_preset = preset.filter(|_| matched.origin != PresetOrigin::ContextOnly);
        let reference_window = preset.and_then(|p| p.context_window);
        let context_reference = if preset.is_some_and(|p| p.context_catalog_url.is_some()) {
            CapabilitySource::Catalog
        } else {
            CapabilitySource::Official
        };
        let service_window = caps.and_then(|c| c.context_window).filter(|limit| {
            context_reference == CapabilitySource::Catalog
                || reference_window.is_none_or(|reference| *limit < reference)
        });
        let (context_window, context_source) =
            if let Some(override_window) = setting.and_then(|s| s.context_window) {
                (Some(override_window), Some(CapabilitySource::User))
            } else if let Some(service_window) = service_window {
                (Some(service_window), Some(CapabilitySource::Provider))
            } else {
                let has_reference =
                    reference_window.is_some() || preset.is_some_and(|p| p.context_label.is_some());
                (reference_window, has_reference.then_some(context_reference))
            };
        let (image_input, image_source) = capability(
            setting.and_then(|s| s.image_input),
            caps.and_then(|c| c.image_input),
            protocol_preset.and_then(|p| p.image_input),
        );
        let (output_limit, output_source) = capability(
            None,
            caps.and_then(|c| c.max_output_tokens)
                .map(|n| n.to_string()),
            protocol_preset.and_then(|p| p.output_limit.clone()),
        );
        Self {
            version: state.catalog_version().into(),
            origin: matched.origin,
            candidates: matched.candidates,
            definition: preset.cloned().map(Box::new),
            context_window,
            context_source,
            image_input,
            image_source,
            output_limit,
            output_source,
        }
    }
    pub fn native(
        state: &Snapshot,
        model: &str,
        protocol: &ApiProtocol,
        caps: Option<&ModelCapabilities>,
    ) -> Self {
        let matched = PresetMatcher::native(protocol, state.catalog_entries()).resolve(model);
        Self::build(state, matched, None, caps)
    }
}

impl Snapshot {
    pub fn model_effort_allowed(
        &self,
        provider: &Provider,
        model: &str,
        effort: &ReasoningEffort,
    ) -> bool {
        let declared = provider
            .models
            .iter()
            .find(|m| m.id == model)
            .map(|m| &m.capabilities.reasoning_efforts);
        let matched = PresetMatcher::new(provider, &self.model_settings, self.catalog_entries())
            .resolve(model);
        declared.is_none_or(|d| d.is_empty() || d.contains(effort))
            && (matched.origin == PresetOrigin::ContextOnly
                || matched
                    .definition(self.catalog_entries())
                    .is_none_or(|p| p.efforts.is_empty() || p.efforts.contains(effort)))
    }

    pub fn model_preset(&self, provider: &Provider, model: &str) -> RunModelPreset {
        let matcher = PresetMatcher::new(provider, &self.model_settings, self.catalog_entries());
        let record = provider.models.iter().find(|m| m.id == model);
        RunModelPreset::build(
            self,
            matcher.resolve(model),
            matcher.settings.get(model).copied(),
            record.map(|m| &m.capabilities),
        )
    }
    pub fn provider_presets(&self, provider: &Provider) -> BTreeMap<String, ModelPresetMatch> {
        PresetMatcher::new(provider, &self.model_settings, self.catalog_entries())
            .project(&provider.models)
    }

    pub fn preset_matches(&self) -> PresetIndex {
        self.providers
            .iter()
            .map(|p| (p.id.clone(), self.provider_presets(p)))
            .collect()
    }
}
