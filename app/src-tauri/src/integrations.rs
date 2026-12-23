use crate::commands::{ApplicationState, with_store};
use hanaloom_core::{
    AppError, IntegrationInventory, ModelEntry, ModelTestResult, Provider, SaveProviderInput,
    Snapshot, Store,
};
use hanaloom_integrations::{http, providers};
use tauri::{Emitter, State};

pub(crate) fn publish(app: &tauri::AppHandle, snapshot: Snapshot) -> Snapshot {
    let _ = app.emit("state-committed", snapshot.revision);
    snapshot
}

#[tauri::command]
pub async fn accounts_sync(
    service: State<'_, hanaloom_integrations::chat_service::ChatService>,
    automatic: Option<bool>,
) -> Result<String, AppError> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.sync_logins(automatic != Some(true)))
        .await
        .map_err(|_| AppError::new("worker", "同步账号清单失败。"))?
}

#[tauri::command]
pub async fn account_activate(
    service: State<'_, hanaloom_integrations::chat_service::ChatService>,
    id: String,
) -> Result<String, AppError> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        hanaloom_integrations::accounts::activate_linked_account(&service, &id)
    })
    .await
    .map_err(|_| AppError::new("worker", "切换账号失败。"))?
}

#[tauri::command]
pub async fn accounts_list(
    state: State<'_, ApplicationState>,
) -> Result<Vec<hanaloom_core::AccountRow>, AppError> {
    with_store(&state, |store| hanaloom_integrations::accounts::list(store)).await
}

#[tauri::command]
pub async fn account_login(
    app: tauri::AppHandle,
    service: State<'_, hanaloom_integrations::chat_service::ChatService>,
    tools: State<'_, crate::tools::ToolState>,
    name: String,
    expected_revision: u32,
) -> Result<Snapshot, AppError> {
    let service = service.inner().clone();
    let data = tools.directory.clone();
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        service.add_login(&data, &name, expected_revision)
    })
    .await
    .map_err(|_| AppError::new("worker", "登录进程无法启动。"))??;
    Ok(publish(&app, snapshot))
}

#[tauri::command]
pub async fn account_refresh(
    service: State<'_, hanaloom_integrations::chat_service::ChatService>,
    id: String,
    force: bool,
) -> Result<hanaloom_core::AccountQuota, AppError> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.login_quota(&id, force))
        .await
        .map_err(|_| AppError::new("worker", "额度查询已中断。"))?
}

#[tauri::command]
pub async fn provider_balance(
    service: State<'_, hanaloom_integrations::chat_service::ChatService>,
    id: String,
    force: bool,
) -> Result<hanaloom_core::AccountQuota, AppError> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.provider_balance(&id, force))
        .await
        .map_err(|_| AppError::new("worker", "余额查询已中断。"))?
}

#[tauri::command]
pub async fn cached_provider_balance(
    state: State<'_, ApplicationState>,
    id: String,
) -> Result<Option<hanaloom_core::AccountQuota>, AppError> {
    with_store(&state, move |store| {
        hanaloom_integrations::accounts::cached_provider_balance(store, &id)
    })
    .await
}

#[tauri::command]
pub async fn model_preset_matches(
    state: State<'_, ApplicationState>,
) -> Result<hanaloom_core::PresetIndex, AppError> {
    with_store(&state, |store| {
        Ok(store.dispatch_snapshot()?.preset_matches())
    })
    .await
}

#[tauri::command]
pub async fn integration_inventory(
    app: tauri::AppHandle,
) -> Result<IntegrationInventory, AppError> {
    let (snapshot, runtimes) = crate::tools::detect_tools(&app).await?;
    tauri::async_runtime::spawn_blocking(move || {
        hanaloom_integrations::inventory(snapshot.catalog_entries(), runtimes)
    })
    .await
    .map_err(|_| AppError::new("worker", "读取工具配置失败。"))
}

#[tauri::command]
pub async fn preview_provider_models(
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    input: SaveProviderInput,
) -> Result<Vec<ModelEntry>, AppError> {
    let (provider, secret) = with_store(&state, move |store| {
        let snapshot = store.snapshot()?;
        if snapshot.revision != expected_revision {
            return Err(AppError::new("conflict", "配置已变化，请重新获取模型。"));
        }
        providers::prepare_discovery(&snapshot, input)
    })
    .await?;
    http::discover(&provider, &secret).await
}

#[tauri::command]
pub async fn save_provider(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    input: SaveProviderInput,
) -> Result<Snapshot, AppError> {
    Ok(publish(
        &app,
        with_store(&state, move |store| {
            providers::save(store, expected_revision, input)
        })
        .await?,
    ))
}

#[tauri::command]
pub async fn refresh_tool_models(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    native_id: String,
) -> Result<Snapshot, AppError> {
    save_native_models(
        &app,
        &state,
        expected_revision,
        native_id,
        NativeModels::Tool,
        false,
    )
    .await
}

#[tauri::command]
pub async fn import_native(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    native_id: String,
) -> Result<Snapshot, AppError> {
    save_native_models(
        &app,
        &state,
        expected_revision,
        native_id,
        NativeModels::Import,
        false,
    )
    .await
}

#[tauri::command]
pub async fn discover_models(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    provider_id: String,
) -> Result<Snapshot, AppError> {
    discover_service_models(&app, &state, expected_revision, provider_id, false).await
}

pub(crate) fn manual_service(provider: &Provider) -> Result<(), AppError> {
    if !hanaloom_core::provider_assignable(provider) {
        return Err(AppError::new(
            "native_readonly",
            "此操作只适用于手动添加的模型服务。",
        ));
    }
    Ok(())
}

pub(crate) async fn discover_service_models(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    expected_revision: u32,
    provider_id: String,
    external: bool,
) -> Result<Snapshot, AppError> {
    let id = provider_id.clone();
    let (provider, secret, epoch) = with_store(state, move |store| {
        let epoch = external
            .then(|| store.external_collaboration_epoch(None))
            .transpose()?;
        let snapshot = store.snapshot()?;
        if snapshot.revision != expected_revision {
            return Err(AppError::new("conflict", "配置已变化，请刷新后获取模型。"));
        }
        let provider = providers::find(&snapshot, &id)?;
        if external {
            manual_service(&provider)?;
        }
        let secret = providers::resolve(&provider)?;
        Ok((provider, secret, epoch))
    })
    .await?;
    // 网络请求不持有数据库锁；迟到的响应依然按发起时的版本提交。
    let models = http::discover(&provider, &secret).await?;
    let app = app.clone();
    with_store(state, move |store| {
        if epoch.is_some() {
            store.external_collaboration_epoch(epoch)?;
        }
        let next = providers::add_models(store, expected_revision, &provider_id, models)?;
        Ok(publish(&app, next))
    })
    .await
}

#[tauri::command]
pub async fn discover_native_models(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    native_id: String,
) -> Result<Snapshot, AppError> {
    save_native_models(
        &app,
        &state,
        expected_revision,
        native_id,
        NativeModels::Service,
        false,
    )
    .await
}

#[derive(Clone, Copy)]
pub(crate) enum NativeModels {
    Import,
    Service,
    Tool,
}

pub(crate) async fn save_native_models(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    expected_revision: u32,
    native_id: String,
    source: NativeModels,
    external: bool,
) -> Result<Snapshot, AppError> {
    let prepare = move |store: &mut Store| {
        let epoch = external
            .then(|| store.external_collaboration_epoch(None))
            .transpose()?;
        let snapshot = store.snapshot()?;
        if snapshot.revision != expected_revision {
            return Err(AppError::new(
                "conflict",
                "配置已变化，请重新选择工具的模型来源。",
            ));
        }
        Ok((snapshot, epoch))
    };
    if matches!(source, NativeModels::Import) {
        let snapshot = with_store(state, move |store| {
            if external {
                prepare(store)?;
            }
            providers::import_native(store, expected_revision, &native_id)
        })
        .await?;
        return Ok(publish(app, snapshot));
    }
    let (snapshot, epoch) = with_store(state, prepare).await?;
    let (provider, models) = match source {
        NativeModels::Tool => {
            let installation =
                hanaloom_integrations::tool_lifecycle::preferred_tool(&snapshot, "codex")
                    .cloned()
                    .ok_or_else(|| {
                        AppError::new("install_required", "请先安装 Codex，再刷新工具模型目录。")
                    })?;
            tauri::async_runtime::spawn_blocking(move || {
                hanaloom_integrations::tool_models::discover(&installation, &native_id)
            })
            .await
            .map_err(|_| AppError::new("worker", "读取工具模型目录失败。"))??
        }
        _ => providers::discover_native(native_id).await?,
    };
    let snapshot = with_store(state, move |store| {
        if epoch.is_some() {
            store.external_collaboration_epoch(epoch)?;
        }
        match source {
            NativeModels::Tool => {
                providers::finish_tool_discovery(store, expected_revision, &provider, models)
            }
            _ => providers::finish_native_discovery(store, expected_revision, &provider, models),
        }
    })
    .await?;
    Ok(publish(app, snapshot))
}

#[tauri::command]
pub async fn add_model(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    provider_id: String,
    model_id: String,
) -> Result<Snapshot, AppError> {
    Ok(publish(
        &app,
        with_store(&state, move |store| {
            add_service_model(store, expected_revision, &provider_id, &model_id)
        })
        .await?,
    ))
}

pub(crate) fn add_service_model(
    store: &mut Store,
    expected_revision: u32,
    provider_id: &str,
    model_id: &str,
) -> Result<Snapshot, AppError> {
    let model_id = model_id.trim().to_owned();
    providers::add_models(
        store,
        expected_revision,
        provider_id,
        vec![ModelEntry {
            id: model_id.clone(),
            name: model_id,
            source: "manual".into(),
            capabilities: Default::default(),
        }],
    )
}

#[tauri::command]
pub async fn test_model(
    state: State<'_, ApplicationState>,
    provider_id: String,
    model_id: String,
) -> Result<ModelTestResult, AppError> {
    test_service_model(&state, provider_id, model_id, false).await
}

pub(crate) async fn test_service_model(
    state: &ApplicationState,
    provider_id: String,
    model_id: String,
    external: bool,
) -> Result<ModelTestResult, AppError> {
    let (provider, secret, epoch) = with_store(state, move |store| {
        let epoch = external
            .then(|| store.external_collaboration_epoch(None))
            .transpose()?;
        let provider = providers::find(&store.snapshot()?, &provider_id)?;
        if external {
            manual_service(&provider)?;
        }
        let secret = providers::resolve(&provider)?;
        Ok((provider, secret, epoch))
    })
    .await?;
    let result = http::test_model(&provider, &secret, &model_id).await;
    if epoch.is_some() {
        with_store(state, move |store| {
            store.external_collaboration_epoch(epoch)
        })
        .await?;
    }
    result
}

#[tauri::command]
pub async fn provider_references(
    state: State<'_, ApplicationState>,
    provider_id: String,
) -> Result<Vec<hanaloom_core::ProviderReferenceGroup>, AppError> {
    with_store(&state, move |store| {
        Ok(store.snapshot()?.provider_references(&provider_id))
    })
    .await
}

#[tauri::command]
pub async fn remove_provider(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    provider_id: String,
) -> Result<Snapshot, AppError> {
    Ok(publish(
        &app,
        with_store(&state, move |store| {
            providers::remove(store, expected_revision, &provider_id)
        })
        .await?,
    ))
}
