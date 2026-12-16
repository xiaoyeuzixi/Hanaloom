//! 按调用方指定的视图投影状态，单独打开对象时才返回完整配置。
use super::invalid;
use hanaloom_core::{AppError, Store};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Section {
    #[default]
    All,
    Summary,
    Running,
    Projects,
    Sessions,
    Tasks,
    Teams,
    Models,
    Presets,
    Settings,
    Prompt,
    Window,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StateQuery {
    #[serde(default)]
    pub(super) view: Section,
    #[serde(default)]
    offset: usize,
    session_id: Option<String>,
    team_id: Option<String>,
    provider_id: Option<String>,
    member: Option<hanaloom_core::Member>,
    preset: Option<hanaloom_core::TeamPrompt>,
    prompts: Option<hanaloom_core::SessionPrompts>,
}

/// 切片保留存储顺序供状态查询使用，对外列表仍显示最新项在前。
fn recent<'a, T>(items: &'a [T], offset: usize, result: &mut Value) -> &'a [T] {
    let end = items.len().saturating_sub(offset);
    let start = end.saturating_sub(50);
    result["total"] = json!(items.len());
    result["nextOffset"] = json!((start > 0).then_some(items.len() - start));
    &items[start..end]
}

#[cfg(test)]
#[test]
fn recent_preserves_order_and_paginates_without_gaps_or_offset_overflow() {
    let items: Vec<_> = (0..103).collect();
    let mut result = json!({});
    let mut ids = Vec::new();
    for (offset, next) in [(0, Some(50)), (50, Some(100)), (100, None)] {
        let page = recent(&items, offset, &mut result);
        ids.extend(page.iter().rev().copied());
        assert_eq!(result["total"], 103);
        assert_eq!(result["nextOffset"], json!(next));
    }
    assert_eq!(ids, items.iter().rev().copied().collect::<Vec<_>>());
    assert!(recent(&items, usize::MAX, &mut result).is_empty());
    assert!(result["nextOffset"].is_null());
}

pub(super) fn view(s: &mut Store, query: StateQuery) -> Result<Value, AppError> {
    s.require_external_access()?;
    let data = s.dispatch_snapshot()?;
    let StateQuery {
        view,
        offset,
        session_id,
        team_id,
        provider_id,
        member,
        preset,
        prompts,
    } = query;
    if (offset != 0
        && !matches!(
            view,
            Section::All | Section::Sessions | Section::Tasks | Section::Teams | Section::Presets
        ))
        || (team_id.is_some() && (view != Section::Teams || offset != 0))
        || (provider_id.is_some() && view != Section::Presets)
        || (session_id.is_some()
            && (!matches!(view, Section::Tasks | Section::Sessions) || offset != 0))
        || (view != Section::Prompt && (member.is_some() || preset.is_some() || prompts.is_some()))
    {
        return Err(invalid());
    }
    let mut result = json!({"revision":data.revision,"view":data.view,"settingsTab":data.settings_tab,
        "activeProjectId":data.active_project_id,"activeSessionId":data.active_session_id,"chatDraft":data.chat_draft,
        "access":s.external_mcp_access()?});
    if view == Section::Running {
        result["running"] = json!(s.external_running()?);
        return Ok(result);
    }
    if view == Section::Prompt {
        result["prompt"] = json!(hanaloom_core::resolve_prompt(
            &member.ok_or_else(invalid)?,
            &preset.unwrap_or_default(),
            &prompts.unwrap_or_default()
        )?);
        return Ok(result);
    }
    if view == Section::Presets {
        let catalog = data.catalog_entries();
        let page = catalog.iter().skip(offset).take(20).collect::<Vec<_>>();
        let end = offset.saturating_add(page.len());
        result["version"] = json!(data.catalog_version());
        result["presets"] = json!(page);
        result["nextOffset"] = json!((end < catalog.len()).then_some(end));
        if let Some(provider) = provider_id {
            let selected = data.providers.iter().find(|p| p.id == provider);
            result["matches"] = json!(selected.map(|p| data.provider_presets(p)));
        }
        result["previousVersion"] = json!(data.previous_catalog_version);
    }
    let include = |section| view == Section::All || view == section;
    if include(Section::Projects) {
        result["projects"] = json!(data.projects);
        result["archivedProjects"] = json!(data.archived_projects);
    }
    if include(Section::Sessions) {
        let sessions = if let Some(id) = &session_id {
            data.sessions
                .iter()
                .find(|s| s.id == *id)
                .map(std::slice::from_ref)
                .unwrap_or_default()
        } else {
            &data.sessions
        };
        let page = recent(sessions, offset, &mut result);
        result["sessions"] = json!(page.iter().rev().collect::<Vec<_>>());
    }
    if view == Section::Teams {
        if let Some(id) = team_id {
            result["team"] = json!(data.teams.iter().find(|t| t.id == id));
        } else {
            // 集群可能有数百位成员。列表不传个人提示词，打开指定团队才读取完整配置。
            let teams = recent(&data.teams, offset, &mut result).iter().rev()
                .map(|team|json!({"id":team.id,"name":team.name,"projectId":team.project_id,"memberCount":team.members.len()}))
                .collect::<Vec<_>>();
            result["teams"] = json!(teams);
        }
    } else if view == Section::All {
        result["teams"] = json!(data.teams);
    }
    if include(Section::Tasks) {
        let tasks = if view == Section::Tasks && session_id.is_none() {
            let tasks = recent(&data.tasks, offset, &mut result);
            result["tasks"] = json!(tasks.iter().rev().map(|t|json!({"sessionId":t.session_id,"mode":t.mode,
                "teamName":t.team_name,"source":t.source,"hostId":t.host_id,"selected":t.start_members.len()})).collect::<Vec<_>>());
            tasks
        } else {
            let tasks = match session_id {
                Some(id) => data.task(&id).map(std::slice::from_ref).unwrap_or_default(),
                None => &data.tasks,
            };
            result["tasks"] = json!(tasks);
            tasks
        };
        result["taskRuns"] = json!(s.task_runs_for(tasks)?);
    }
    if include(Section::Models) {
        // 只投影可展示的配置。凭据引用、服务地址、安装位置和登录材料留在本机凭据服务。
        let providers=data.providers.iter().map(|p|json!({
        "id":p.id,"name":p.name,"protocol":p.protocol,"models":p.models.iter().map(|m|&m.id).collect::<Vec<_>>()
    })).collect::<Vec<_>>();
        result["providers"] = json!(providers);
        result["toolModels"] = json!(data.active_tool_models().collect::<Vec<_>>());
        result["modelSettings"] = json!(data.model_settings);
    }
    if include(Section::Settings) {
        result["theme"] = json!(data.theme);
        result["language"] = json!(data.language);
        result["reducedMotion"] = json!(data.reduced_motion);
        result["windowCloseBehavior"] = json!(data.window_close_behavior);
        result["desktopTools"] = json!(data.desktop_tools);
        result["maxConcurrentRuns"] = json!(data.max_concurrent_runs);
        result["disabledRuntimes"] = json!(data.disabled_runtimes);
    }
    Ok(result)
}
