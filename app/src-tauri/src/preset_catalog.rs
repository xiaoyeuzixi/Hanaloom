use crate::commands::{ApplicationState, with_store};
use hanaloom_core::{AppError, ExternalMcpAccess, PresetPackage, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Mutex;
use tauri::{Emitter, Manager};

#[derive(Default)]
pub(crate) struct CheckedCatalog(Mutex<Option<PresetPackage>>);

#[derive(Debug, Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum CatalogRequest {
    Check,
    Apply {
        expected_revision: u32,
        digest: String,
    },
    Rollback {
        expected_revision: u32,
    },
}

fn access(store: &Store, write: bool) -> Result<(), AppError> {
    let level = store.external_mcp_access()?;
    if level == ExternalMcpAccess::Off || (write && level != ExternalMcpAccess::Collaborate) {
        return Err(AppError::new(
            "mcp_access",
            "当前全局 MCP 权限不允许这项操作。",
        ));
    }
    Ok(())
}

fn missing() -> AppError {
    AppError::new("catalog_check", "请先检查预设更新，再应用所选版本。")
}

pub(crate) async fn operate(
    app: &tauri::AppHandle,
    request: CatalogRequest,
) -> Result<Value, AppError> {
    let state = app.state::<ApplicationState>();
    let cache = app.state::<CheckedCatalog>();
    let write = !matches!(request, CatalogRequest::Check);
    with_store(&state, move |s| access(s, write)).await?;
    let (revision, update) = match request {
        CatalogRequest::Check => {
            let package = hanaloom_integrations::preset_feed::fetch().await?;
            let (package, result) = with_store(&state, move |store| {
                access(store, false)?;
                let snapshot = store.snapshot()?;
                let preview = package.preview(&snapshot)?;
                let result = json!({
                    "revision": snapshot.revision,
                    "version": snapshot.catalog_version(),
                    "preview": preview
                });
                Ok((package, result))
            })
            .await?;
            *cache.0.lock().map_err(|_| missing())? = Some(package);
            return Ok(result);
        }
        CatalogRequest::Apply {
            expected_revision,
            digest,
        } => {
            let package = cache
                .0
                .lock()
                .map_err(|_| missing())?
                .clone()
                .ok_or_else(missing)?;
            (expected_revision, Some((package, digest)))
        }
        CatalogRequest::Rollback { expected_revision } => (expected_revision, None),
    };
    let next = with_store(&state, move |store| {
        access(store, true)?;
        store.change_preset_catalog(revision, update)
    })
    .await?;
    let _ = app.emit("state-committed", next.revision);
    Ok(json!({
        "revision": next.revision,
        "version": next.catalog_version(),
        "previousVersion": next.previous_catalog_version
    }))
}
