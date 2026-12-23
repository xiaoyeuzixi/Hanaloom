use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ApiProtocol {
    OpenAiChat,
    OpenAiResponses,
    Anthropic,
    Gemini,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AuthKind {
    ApiKey,
    Bearer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CredentialRef {
    None,
    Vault { id: String },
    Native { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub source: String,
    #[serde(default)]
    pub capabilities: ModelCapabilities,
}

/// 合并接口及工具目录时保留已有的手填型号和能力声明。
pub fn merge_models(existing: &[ModelEntry], additions: Vec<ModelEntry>) -> Vec<ModelEntry> {
    let mut result = existing.to_vec();
    let mut positions = std::collections::HashMap::with_capacity(result.len() + additions.len());
    for (index, model) in result.iter().enumerate() {
        positions.entry(model.id.clone()).or_insert(index);
    }
    for entry in additions {
        if let Some(&index) = positions.get(&entry.id) {
            if entry.source == "native" && result[index].source != "manual" {
                result[index] = entry;
            } else if entry.source == "discovered" && entry.capabilities.context_window.is_some() {
                result[index].capabilities.context_window = entry.capabilities.context_window;
            }
        } else {
            positions.insert(entry.id.clone(), result.len());
            result.push(entry);
        }
    }
    result.sort_by(|a, b| a.id.cmp(&b.id));
    result
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilities {
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub image_input: Option<bool>,
    pub reasoning_efforts: Vec<crate::ReasoningEffort>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub protocol: ApiProtocol,
    pub auth_kind: AuthKind,
    pub credential: CredentialRef,
    pub models: Vec<ModelEntry>,
    pub source: String,
    /// 已完成一次工具目录读取；空目录也有效，重启后不重复探测。
    #[serde(default)]
    pub tool_catalog_loaded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub provider_id: String,
    pub model_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ProviderReferenceKind {
    Session,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReferenceGroup {
    pub kind: ProviderReferenceKind,
    pub total: usize,
    pub names: Vec<String>,
}

impl ProviderReferenceGroup {
    fn new<'a>(kind: ProviderReferenceKind, names: impl Iterator<Item = &'a str>) -> Self {
        let mut group = Self {
            kind,
            total: 0,
            names: Vec::new(),
        };
        for name in names {
            group.total += 1;
            if group.names.len() < 4 {
                let line = name.trim().lines().next().unwrap_or_default();
                let safe = crate::conversation_export::hide_private_location(line);
                let mut chars = safe.chars().filter(|c| !c.is_control());
                let mut preview: String = chars.by_ref().take(60).collect();
                if chars.next().is_some() {
                    preview.push('…');
                }
                group.names.push(preview);
            }
        }
        group
    }
}

/// 服务凭据只保存一份；工具分配不复制密钥或改写用户的 CLI 配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolModels {
    pub runtime_id: String,
    pub provider_ids: Vec<String>,
}

/// 空值表示沿用模型或工具的默认值，不能将未知能力自动声明为支持。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub match_prefix_aliases: Option<bool>,
    pub provider_id: String,
    pub model_id: String,
    pub context_window: Option<u32>,
    pub image_input: Option<bool>,
}

impl crate::Snapshot {
    /// 一个配置可能含多个使用同一服务的成员，按可编辑的配置对象计数。
    pub fn provider_references(&self, provider_id: &str) -> Vec<ProviderReferenceGroup> {
        use ProviderReferenceKind::*;
        let uses = |member: &crate::Member| {
            member
                .model
                .as_ref()
                .is_some_and(|model| model.provider_id == provider_id)
        };
        [ProviderReferenceGroup::new(
            Session,
            self.sessions
                .iter()
                .rev()
                .filter(|item| item.members.iter().any(uses))
                .map(|item| item.title.as_str()),
        )]
        .into_iter()
        .filter(|group| group.total > 0)
        .collect()
    }
}

pub fn provider_available(snapshot: &crate::Snapshot, runtime: &str, provider: &Provider) -> bool {
    if let CredentialRef::Native { id } = &provider.credential {
        return id.starts_with(&format!("{runtime}:"));
    }
    provider_assignable(provider)
        && snapshot
            .tool_models
            .iter()
            .any(|b| b.runtime_id == runtime && b.provider_ids.contains(&provider.id))
}

/// 只有用户手动添加的独立服务可以分配，原工具连接不能跨工具共享。
pub fn provider_assignable(provider: &Provider) -> bool {
    provider.source == "manual" && !matches!(provider.credential, CredentialRef::Native { .. })
}

/// 旧数据中的原生服务分配也不能扩大型号使用范围。
pub fn model_available(
    snapshot: &crate::Snapshot,
    runtime: &str,
    provider: &Provider,
    model_id: &str,
) -> bool {
    match &provider.credential {
        CredentialRef::Native { id } => {
            id.starts_with(&format!("{runtime}:"))
                && provider
                    .models
                    .iter()
                    .any(|m| m.id == model_id && m.source == "native")
        }
        _ => {
            provider_available(snapshot, runtime, provider)
                && provider.models.iter().any(|m| m.id == model_id)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeModelSelection {
    pub runtime_id: String,
    pub profile_id: String,
    pub model_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NativeProfile {
    #[serde(default)]
    pub preset_matches: std::collections::BTreeMap<String, crate::ModelPresetMatch>,
    pub id: String,
    pub runtime_id: String,
    pub name: String,
    pub model: Option<String>,
    pub models: Vec<ModelEntry>,
    pub protocol: ApiProtocol,
    pub importable: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeEntry {
    #[serde(default)]
    pub reasoning_efforts: Vec<crate::ReasoningEffort>,
    pub id: String,
    #[serde(default)]
    pub chat_images: bool,
    pub project_permissions: Vec<crate::PermissionMode>,
    pub name: String,
    pub installed: bool,
    pub runnable: bool,
    #[serde(default)]
    pub needs_node: bool,
    pub using_system: bool,
    pub source_url: String,
    pub transport: String,
    pub note: String,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub installable: bool,
    pub managed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolInstallation {
    pub runtime_id: String,
    pub version: String,
    pub root: String,
    pub entry: String,
    pub node_based: bool,
}

/// 补齐运行环境后仍由原安装器管理系统 CLI，不能把它登记为应用可卸载的副本。
pub enum ToolOutcome {
    Managed(ToolInstallation),
    System(ToolInstallation),
    Removed,
}

// 只约定协议基线和新安装时的推荐版本。现有安装不必与推荐版本完全相同。
fn adapter_release(runtime: &str) -> Option<(&'static str, &'static str)> {
    match runtime {
        "codex" => Some(("0.174.0", "0.178.0")),
        "deepSeekHarness" => Some(("0.2.2-rc.5", "0.3.0-rc.4")),
        _ => None,
    }
}

pub fn adapter_install_version(runtime: &str) -> Option<&'static str> {
    adapter_release(runtime).map(|(_, recommended)| recommended)
}

pub fn adapter_accepts_version(runtime: &str, version: &str) -> bool {
    let Some((minimum, _)) = adapter_release(runtime) else {
        return true;
    };
    let Ok(current) = semver::Version::parse(version) else {
        return false;
    };
    let minimum = semver::Version::parse(minimum).expect("适配器的协议基线应为有效版本");
    current.major == minimum.major && current.cmp_precedence(&minimum).is_ge()
}

impl ToolInstallation {
    pub(crate) fn usable(&self) -> bool {
        adapter_accepts_version(&self.runtime_id, &self.version)
            && std::path::Path::new(&self.entry).is_file()
    }
}

impl crate::Snapshot {
    pub fn managed_tool(&self, runtime: &str) -> Option<&ToolInstallation> {
        self.installations
            .iter()
            .find(|item| item.runtime_id == runtime)
    }

    pub fn runnable_tool(&self, runtime: &str) -> Option<&ToolInstallation> {
        self.managed_tool(runtime)
            .filter(|item| item.usable())
            .or_else(|| self.system_tool(runtime))
    }

    pub fn system_tool(&self, runtime: &str) -> Option<&ToolInstallation> {
        self.local_installations
            .iter()
            .find(|item| item.runtime_id == runtime && item.usable())
    }

    pub fn runnable_tools(&self) -> impl Iterator<Item = &ToolInstallation> {
        self.installations
            .iter()
            .filter(|item| item.usable())
            .chain(self.local_installations.iter().filter(move |item| {
                item.usable()
                    && !self
                        .managed_tool(&item.runtime_id)
                        .is_some_and(ToolInstallation::usable)
            }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ToolOperationKind {
    Install,
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolOperation {
    pub id: String,
    pub runtime_id: String,
    #[serde(default)]
    pub kind: Option<ToolOperationKind>,
    pub phase: String,
    pub message: String,
    #[serde(default)]
    pub error_code: Option<String>,
    pub finished: bool,
}

impl ToolOperation {
    pub fn queued(id: String, runtime_id: String, kind: ToolOperationKind) -> Self {
        let uninstall = kind == ToolOperationKind::Uninstall;
        Self {
            id,
            runtime_id,
            kind: Some(kind),
            phase: if uninstall { "uninstalling" } else { "queued" }.into(),
            message: if uninstall {
                "正在卸载应用管理的版本…"
            } else {
                "等待检查工具版本…"
            }
            .into(),
            error_code: None,
            finished: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ToolUpdateStatus {
    Available,
    Incompatible,
    Current,
    Unknown,
    Failed,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ToolUpdate {
    pub runtime_id: String,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    /// Unix 秒；检查失败也记录时间，但不能被解释为已是最新。
    pub checked_at: u32,
    pub status: ToolUpdateStatus,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInventory {
    pub runtimes: Vec<RuntimeEntry>,
    pub profiles: Vec<NativeProfile>,
    pub warnings: Vec<String>,
}

// 凭据输入不实现 Debug，且绝不进入 Snapshot、事件或日志。
#[derive(Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SaveProviderInput {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub protocol: ApiProtocol,
    pub api_key: Option<String>,
    pub no_auth: bool,
    pub auth_kind: AuthKind,
    /// None 兼容旧调用并保留分配；空列表明确取消分配。
    #[serde(default)]
    pub runtime_ids: Option<Vec<String>>,
    /// 本次选中的新型号和能力更新。省略时保留原目录。
    #[serde(default)]
    pub models: Vec<ModelEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelTestResult {
    pub succeeded: bool,
    pub elapsed_ms: u32,
    pub message: String,
}
