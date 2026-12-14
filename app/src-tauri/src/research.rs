use crate::commands::{ApplicationState, with_store};
use crate::file_export::{Format, save_text};
use hanaloom_core::{AppError, Snapshot, WebPage};
use hanaloom_integrations::research::{self, SearchSettings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{Emitter, State};

type PageGate = tokio::sync::Mutex<Option<AppError>>;
type PageGates = std::collections::HashMap<(String, String), std::sync::Weak<PageGate>>;
static PAGES: std::sync::LazyLock<std::sync::Mutex<PageGates>> =
    std::sync::LazyLock::new(Default::default);

#[tauri::command]
pub async fn read_web_page(
    state: State<'_, ApplicationState>,
    run_id: String,
    source_id: String,
) -> Result<WebPage, AppError> {
    read_page(&state, run_id, source_id, false).await
}

pub(crate) async fn read_page(
    state: &ApplicationState,
    run: String,
    source: String,
    external: bool,
) -> Result<WebPage, AppError> {
    let lookup = || {
        let (run, source) = (run.clone(), source.clone());
        with_store(state, move |s| {
            if external {
                s.require_external_access()?;
            }
            let (origin, item) = s.page_source(&run, &source)?;
            let cached = s.cached_page(&origin, &source)?;
            Ok((origin, item, cached))
        })
    };
    let (origin, _, cached) = lookup().await?;
    if let Some(page) = cached {
        return Ok(page);
    }
    let gate = {
        let mut gates = PAGES
            .lock()
            .map_err(|_| AppError::new("page_queue", "正文读取队列不可用。"))?;
        gates.retain(|_, v| v.strong_count() > 0);
        let entry = gates.entry((origin, source.clone())).or_default();
        let gate = entry.upgrade().unwrap_or_default();
        *entry = std::sync::Arc::downgrade(&gate);
        gate
    };
    let mut previous_error = gate.lock().await;
    let (_, item, cached) = lookup().await?;
    if let Some(page) = cached {
        return Ok(page);
    }
    if let Some(error) = previous_error.as_ref() {
        return Err(error.clone());
    }
    if external {
        with_store(state, move |store| store.require_external_access()).await?;
    }
    let page = research::fetch_page(&item.url)
        .await
        .inspect_err(|error| *previous_error = Some(error.clone()))?;
    // 请求期间可能撤销授权或删除会话。写入和返回正文前再次核对。
    with_store(state, move |s| {
        if external {
            s.require_external_access()?;
        }
        s.save_page(&run, &source, &page)
    })
    .await
}

#[tauri::command]
pub async fn save_web_sources(
    window: tauri::WebviewWindow,
    state: State<'_, ApplicationState>,
    run_id: String,
) -> Result<Option<String>, AppError> {
    let id = uuid::Uuid::parse_str(&run_id)
        .map_err(|_| AppError::new("run_missing", "发言编号无效。"))?;
    let markdown = with_store(&state, move |s| s.evidence_markdown(&run_id)).await?;
    let (title, name) = if crate::appearance::window_english(&window).await {
        ("Save web sources", "Web-sources")
    } else {
        ("保存网页来源", "网页来源")
    };
    save_text(
        window,
        title,
        format!("{name}-{}.md", &id.simple().to_string()[..12]),
        markdown,
        None,
        Format::Markdown,
    )
    .await
}

#[tauri::command]
pub async fn conversation_document(
    state: State<'_, ApplicationState>,
    session_id: String,
) -> Result<hanaloom_core::ConversationDocument, AppError> {
    with_store(&state, move |s| s.conversation_document(&session_id)).await
}

#[tauri::command]
pub async fn save_conversation_document(
    window: tauri::WebviewWindow,
    session_id: String,
    markdown: String,
    project_directory: Option<std::path::PathBuf>,
) -> Result<Option<String>, AppError> {
    let id = uuid::Uuid::parse_str(&session_id)
        .map_err(|_| AppError::new("session_missing", "会话编号无效。"))?;
    let (title, name) = if crate::appearance::window_english(&window).await {
        ("Save conversation", "Conversation")
    } else {
        ("保存会话记录", "会话记录")
    };
    save_text(
        window,
        title,
        format!("{name}-{}.md", &id.simple().to_string()[..12]),
        markdown,
        project_directory,
        Format::Markdown,
    )
    .await
}

#[tauri::command]
pub async fn search_save(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    expected_revision: u32,
    settings: Option<SearchSettings>,
) -> Result<Snapshot, AppError> {
    save_search(&app, &state, expected_revision, settings, false).await
}

async fn save_search(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    expected_revision: u32,
    settings: Option<SearchSettings>,
    external: bool,
) -> Result<Snapshot, AppError> {
    let saved = with_store(state, move |s| {
        if external {
            s.require_external_collaboration()?;
        }
        research::save(s, expected_revision, settings)
    })
    .await?;
    let _ = app.emit("state-committed", saved.revision);
    Ok(saved)
}

#[tauri::command]
pub async fn search_verify(
    app: tauri::AppHandle,
    state: State<'_, ApplicationState>,
    connection_id: String,
) -> Result<Snapshot, AppError> {
    verify_search(&app, &state, connection_id, false).await
}

async fn verify_search(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    connection_id: String,
    external: bool,
) -> Result<Snapshot, AppError> {
    let (connection, epoch) = with_store(state, move |s| {
        let epoch = external
            .then(|| s.external_collaboration_epoch(None))
            .transpose()?;
        let connection = s
            .snapshot()?
            .search
            .filter(|c| c.id == connection_id)
            .ok_or_else(|| AppError::new("search_changed", "请先保存当前搜索服务。"))?;
        Ok((connection, epoch))
    })
    .await?;
    let result = research::search(&connection, "SQLite", "verify").await;
    let saved = with_store(state, move |s| {
        // 降权后再授权也不能沿用上一次授权发出的验证结果。
        if let Some(epoch) = epoch {
            s.external_collaboration_epoch(Some(epoch))?;
        }
        if result?.sources.is_empty() {
            return Err(AppError::new(
                "search_empty",
                "测试检索未返回可用来源，请检查搜索服务。",
            ));
        }
        research::mark_verified(s, &connection.id)
    })
    .await?;
    let _ = app.emit("state-committed", saved.revision);
    Ok(saved)
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ExternalSearchAction {
    Inspect,
    Save {
        expected_revision: u32,
        settings: SearchSettings,
    },
    Verify {
        connection_id: String,
    },
    Remove {
        expected_revision: u32,
    },
}

pub(crate) async fn external_search(
    app: &tauri::AppHandle,
    state: &ApplicationState,
    input: ExternalSearchAction,
) -> Result<Value, AppError> {
    let snapshot = match input {
        ExternalSearchAction::Inspect => {
            with_store(state, |s| {
                s.require_external_access()?;
                s.snapshot()
            })
            .await?
        }
        ExternalSearchAction::Save {
            expected_revision,
            settings,
        } => save_search(app, state, expected_revision, Some(settings), true).await?,
        ExternalSearchAction::Remove { expected_revision } => {
            save_search(app, state, expected_revision, None, true).await?
        }
        ExternalSearchAction::Verify { connection_id } => {
            verify_search(app, state, connection_id, true).await?
        }
    };
    let configured = snapshot.search.is_some();
    let connection = snapshot.automatic_search();
    Ok(json!({
        "revision": snapshot.revision,
        "configured": configured,
        "connection": {
            "id": connection.id,
            "provider": connection.provider,
            "endpoint": connection.endpoint,
            "hasCredential": connection.credential_id.is_some(),
            "verifiedAt": connection.verified_at,
        },
    }))
}
