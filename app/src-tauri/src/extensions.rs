use crate::{
    commands::{ApplicationState, with_store},
    integrations::publish,
};
use hanaloom_core::{AppError, ExtensionEntry, ExtensionKind, Snapshot, Store};
use hanaloom_integrations::{
    extensions::{ImportedExtension, import_package, mcp, skills},
    vault,
};
use serde_json::Value;
use std::path::PathBuf;
use tauri::State;

#[tauri::command]
pub async fn skill_discover() -> Result<Vec<hanaloom_core::LocalSkill>, AppError> {
    tauri::async_runtime::spawn_blocking(hanaloom_integrations::extensions::skills::discover)
        .await
        .map_err(|_| AppError::new("skill_scan", "读取本机技能目录失败。"))?
}

fn check_write(
    store: &Store,
    revision: u32,
    current: u32,
    epoch: Option<u64>,
) -> Result<u64, AppError> {
    let epoch = store.external_collaboration_epoch(epoch)?;
    if current != revision {
        return Err(AppError::new("conflict", "设置已更新，请核对后重试。"));
    }
    Ok(epoch)
}

async fn prepare_write(
    state: &ApplicationState,
    revision: Option<u32>,
) -> Result<Option<(u32, u64)>, AppError> {
    match revision {
        Some(revision) => {
            with_store(state, move |s| {
                Ok(Some((
                    revision,
                    check_write(s, revision, s.snapshot()?.revision, None)?,
                )))
            })
            .await
        }
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn extension_import(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    kind: ExtensionKind,
    path: PathBuf,
) -> Result<(Snapshot, String), AppError> {
    import(&app, &state, kind, path, None).await
}

pub(crate) async fn import(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    kind: ExtensionKind,
    path: PathBuf,
    external_revision: Option<u32>,
) -> Result<(Snapshot, String), AppError> {
    let write = prepare_write(state, external_revision).await?;
    if write.is_some() && !path.is_absolute() {
        return Err(AppError::new(
            "invalid_package",
            "请选择本机文件或文件夹的绝对路径。",
        ));
    }
    let package = tauri::async_runtime::spawn_blocking(move || import_package(kind, &path))
        .await
        .map_err(|_| AppError::new("package_read", "无法读取文件。"))??;
    commit_import(app, state, package, write).await
}

#[tauri::command]
pub async fn skill_import_github(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    url: String,
) -> Result<(Snapshot, String), AppError> {
    import_github(&app, &state, url, None).await
}

pub(crate) async fn import_github(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    url: String,
    external_revision: Option<u32>,
) -> Result<(Snapshot, String), AppError> {
    let source = skills::GithubSkill::parse(&url)?;
    let canonical = source.source_url().to_owned();
    let (installed, write) = with_store(state, move |s| {
        let snapshot = s.snapshot()?;
        let write = external_revision
            .map(|revision| {
                check_write(s, revision, snapshot.revision, None).map(|epoch| (revision, epoch))
            })
            .transpose()?;
        // 同一个永久链接对应同一份内容，已安装时直接返回现有版本。
        let id = snapshot
            .extensions
            .iter()
            .find(|entry| {
                entry.kind == ExtensionKind::Skill
                    && entry.source_url.as_deref() == Some(canonical.as_str())
            })
            .map(|entry| entry.id.clone());
        Ok((id.map(|id| (snapshot, id)), write))
    })
    .await?;
    if let Some(installed) = installed {
        return Ok(installed);
    }
    let package = source.download().await?;
    commit_import(app, state, package, write).await
}

async fn commit_import(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    package: ImportedExtension,
    write: Option<(u32, u64)>,
) -> Result<(Snapshot, String), AppError> {
    let id = package.entry.id.clone();
    with_store(state, move |s| {
        if let Some((revision, epoch)) = write {
            check_write(s, revision, s.snapshot()?.revision, Some(epoch))?;
        }
        s.install_extension_files(package.entry, &package.content, &package.files)
    })
    .await
    .map(|s| (publish(app, s), id))
}

#[tauri::command]
pub async fn extension_connect(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    name: String,
    config: mcp::Connection,
) -> Result<Snapshot, AppError> {
    connect(&app, &state, name, config, None)
        .await
        .map(|(snapshot, _)| snapshot)
}

pub(crate) async fn connect(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    name: String,
    config: mcp::Connection,
    external_revision: Option<u32>,
) -> Result<(Snapshot, String), AppError> {
    let write = prepare_write(state, external_revision).await?;
    let name = name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::new("mcp_name", "请输入 1 到 80 字的服务名称。"));
    }
    let private = serde_json::to_string(&config)
        .map_err(|_| AppError::new("mcp_config", "连接配置无效。"))?;
    if private.encode_utf16().count() > 1200 {
        return Err(AppError::new(
            "mcp_config",
            "启动配置超过系统凭据长度，请缩短参数或使用本地启动程序。",
        ));
    }
    let (version, tools) = mcp::discover(&config).await?;
    let content = serde_json::to_string(&tools)
        .map_err(|_| AppError::new("mcp_schema", "无法读取工具定义。"))?;
    let description = match config {
        mcp::Connection::Stdio { .. } => "本地程序",
        mcp::Connection::Http { .. } => "远程 HTTP",
    };
    let entry = ExtensionEntry {
        id: format!("mcp:{}", uuid::Uuid::new_v4()),
        kind: ExtensionKind::Mcp,
        name,
        description: description.into(),
        version,
        source_url: None,
        file_count: 0,
        enabled: true,
        tools: tools.iter().map(mcp::info).collect(),
    };
    let id = entry.id.clone();
    with_store(state, move |s| {
        if let Some((revision, epoch)) = write {
            check_write(s, revision, s.snapshot()?.revision, Some(epoch))?;
        }
        let key = entry.id.clone();
        vault::put(&key, &private)?;
        let result = s.install_extension(entry, &content);
        if result.is_err() {
            vault::remove(&key)?;
        }
        result
    })
    .await
    .map(|s| (publish(app, s), id))
}

#[tauri::command]
pub async fn extension_change(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    id: String,
    enabled: Option<bool>,
    revision: u32,
) -> Result<Snapshot, AppError> {
    change(&app, &state, id, enabled, revision, false).await
}

pub(crate) async fn change(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    id: String,
    enabled: Option<bool>,
    revision: u32,
    external: bool,
) -> Result<Snapshot, AppError> {
    let (snapshot, cleanup) = with_store(state, move |s| {
        if external {
            s.require_external_collaboration()?;
        }
        let snapshot = s.change_extension(revision, &id, enabled)?;
        let cleanup = (enabled.is_none() && id.starts_with("mcp:")).then(|| vault::remove(&id));
        Ok((snapshot, cleanup))
    })
    .await?;
    let snapshot = publish(app, snapshot);
    cleanup.transpose()?;
    Ok(snapshot)
}

#[tauri::command]
pub async fn skill_remove_many(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    ids: Vec<String>,
    revision: u32,
) -> Result<Snapshot, AppError> {
    remove_skills(&app, &state, ids, revision, false).await
}

pub(crate) async fn remove_skills(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    ids: Vec<String>,
    revision: u32,
    external: bool,
) -> Result<Snapshot, AppError> {
    with_store(state, move |s| {
        if external {
            s.require_external_collaboration()?;
        }
        s.remove_skills(revision, &ids)
    })
    .await
    .map(|snapshot| publish(app, snapshot))
}

#[tauri::command]
pub async fn extension_probe(
    state: State<'_, ApplicationState>,
    id: String,
) -> Result<usize, AppError> {
    probe(&state, id, false).await
}

fn probe_content(store: &Store, id: &str) -> Result<String, AppError> {
    if !store
        .snapshot()?
        .extensions
        .iter()
        .any(|entry| entry.kind == ExtensionKind::Mcp && entry.id == id && entry.enabled)
    {
        return Err(AppError::new("mcp_disabled", "请先启用此服务。"));
    }
    store.extension_content(id)
}

pub(crate) async fn probe(
    state: &ApplicationState,
    id: String,
    external: bool,
) -> Result<usize, AppError> {
    let key = id.clone();
    let (prior, config, epoch) = with_store(state, move |s| {
        let epoch = external
            .then(|| s.external_collaboration_epoch(None))
            .transpose()?;
        let content = probe_content(s, &key)?;
        Ok((content, mcp::stored(&key)?, epoch))
    })
    .await?;
    let result = mcp::discover(&config).await;
    with_store(state, move |s| {
        if epoch.is_some() {
            s.external_collaboration_epoch(epoch)?;
        }
        let current = probe_content(s, &id)?;
        let (_, tools) = result?;
        let previous: Value = serde_json::from_str(&current)
            .map_err(|_| AppError::new("mcp_schema", "工具目录无效。"))?;
        if current != prior || serde_json::to_value(&tools).ok().as_ref() != Some(&previous) {
            return Err(AppError::new(
                "mcp_changed",
                "服务的工具定义已更新，请重新添加。",
            ));
        }
        Ok(tools.len())
    })
    .await
}
