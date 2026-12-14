use super::bridge::tool;
use crate::{
    commands::{ApplicationState, with_store},
    extensions,
};
use hanaloom_core::{AppError, ExtensionEntry, ExtensionKind};
use hanaloom_integrations::extensions::mcp::Connection;
use rmcp::model::Tool;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use tauri::Manager;

const PAGE_SIZE: usize = 20;

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum ExtensionAction {
    DiscoverSkills {
        #[serde(default)]
        offset: usize,
    },
    ImportDiscovered {
        id: String,
        expected_revision: u32,
    },
    List {
        kind: Option<ExtensionKind>,
        #[serde(default)]
        offset: usize,
    },
    Inspect {
        id: String,
    },
    Import {
        kind: ExtensionKind,
        path: PathBuf,
        expected_revision: u32,
    },
    ImportGithub {
        url: String,
        expected_revision: u32,
    },
    ConnectHttp {
        name: String,
        url: String,
        bearer: Option<String>,
        expected_revision: u32,
    },
    ConnectStdio {
        name: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: std::collections::BTreeMap<String, String>,
        expected_revision: u32,
    },
    SetEnabled {
        id: String,
        enabled: bool,
        expected_revision: u32,
    },
    Remove {
        id: String,
        expected_revision: u32,
    },
    RemoveSkills {
        ids: Vec<String>,
        expected_revision: u32,
    },
    Probe {
        id: String,
    },
}

pub(super) fn definition(write: bool) -> Tool {
    let id = json!({"type":"string","minLength":1,"maxLength":200});
    let revision = json!({"type":"integer","minimum":0,"maximum":u32::MAX});
    let mut actions = vec![
        super::bridge::action_schema(
            "discoverSkills",
            &[("offset", json!({"type":"integer","minimum":0}))],
            &[],
        ),
        json!({
            "type":"object","properties":{"action":{"const":"list"},
                "kind":{"enum":["skill","mcp"]},"offset":{"type":"integer","minimum":0}},
            "required":["action"],"additionalProperties":false
        }),
        json!({
            "type":"object","properties":{"action":{"const":"inspect"},"id":id},
            "required":["action","id"],"additionalProperties":false
        }),
    ];
    if write {
        actions.extend([
            super::bridge::action_schema("importDiscovered", &[("id",id.clone()),("expectedRevision",revision.clone())], &["id","expectedRevision"]),
            super::bridge::action_schema("connectStdio", &[
                ("name",json!({"type":"string","minLength":1,"maxLength":80})),
                ("command",json!({"type":"string","minLength":1})),
                ("args",json!({"type":"array","items":{"type":"string"},"writeOnly":true})),
                ("env",json!({"type":"object","additionalProperties":{"type":"string"},"writeOnly":true})),
                ("expectedRevision",revision.clone())
            ], &["name","command","expectedRevision"]),
            json!({
                "type":"object","properties":{"action":{"const":"import"},"kind":{"const":"skill"},
                    "path":{"type":"string","minLength":1},"expectedRevision":revision},
                "required":["action","kind","path","expectedRevision"],"additionalProperties":false
            }),
            json!({
                "type":"object","properties":{"action":{"const":"importGithub"},
                    "url":{"type":"string","minLength":1,"maxLength":2048,"format":"uri"},"expectedRevision":revision},
                "required":["action","url","expectedRevision"],"additionalProperties":false
            }),
            json!({
                "type":"object","properties":{"action":{"const":"connectHttp"},
                    "name":{"type":"string","minLength":1,"maxLength":80},
                    "url":{"type":"string","minLength":1,"format":"uri"},
                    "bearer":{"type":"string","writeOnly":true},"expectedRevision":revision},
                "required":["action","name","url","expectedRevision"],"additionalProperties":false
            }),
            json!({
                "type":"object","properties":{"action":{"const":"setEnabled"},"id":id,
                    "enabled":{"type":"boolean"},"expectedRevision":revision},
                "required":["action","id","enabled","expectedRevision"],"additionalProperties":false
            }),
            json!({
                "type":"object","properties":{"action":{"const":"remove"},"id":id,"expectedRevision":revision},
                "required":["action","id","expectedRevision"],"additionalProperties":false
            }),
            json!({
                "type":"object","properties":{"action":{"const":"removeSkills"},
                    "ids":{"type":"array","items":id,"minItems":1,"uniqueItems":true},"expectedRevision":revision},
                "required":["action","ids","expectedRevision"],"additionalProperties":false
            }),
            json!({
                "type":"object","properties":{"action":{"const":"probe"},"id":id},
                "required":["action","id"],"additionalProperties":false
            }),
        ]);
    }
    tool(
        "hanaloom_extensions",
        if write {
            "list 列出技能和 MCP，inspect 查看详情。discoverSkills 发现本机技能，importDiscovered 用发现的 id 安装。import 用绝对路径，importGithub 用 SKILL.md 永久链接。connectHttp 连接远端服务，connectStdio 会启动本机程序并读取工具目录。setEnabled 启停，remove 移除，removeSkills 批量移除技能，probe 检测可用性。写入带 expectedRevision。"
        } else {
            "list 分页列出已安装的技能和 MCP 服务，inspect 查看版本和工具名称，discoverSkills 查看本机可导入的技能。"
        },
        json!({"type":"object","oneOf":actions}),
    )
}

fn summary(entry: &ExtensionEntry) -> Value {
    json!({
        "id":entry.id,"kind":entry.kind,"name":entry.name,"version":entry.version,
        "enabled":entry.enabled,"description":entry.description,"toolCount":entry.tools.len(),
        "fileCount":entry.file_count
    })
}

pub(super) async fn operate(
    app: &tauri::AppHandle,
    input: ExtensionAction,
) -> Result<Value, AppError> {
    let state = app.state::<ApplicationState>();
    match input {
        ExtensionAction::DiscoverSkills { offset } => {
            let found = extensions::skill_discover().await?;
            with_store(&state, move |s| {
                s.require_external_access()?;
                let snapshot = s.dispatch_snapshot()?;
                // 无法解析的目录使用本机路径作为标识，不向外部发布这些路径。
                let mut skills=found.iter().filter(|v| v.issue.is_none()).skip(offset);
                let items=skills.by_ref().take(PAGE_SIZE).map(|v|json!({"id":v.id,"name":v.name,"source":v.source,
                    "installed":snapshot.extensions.iter().any(|e|e.id==v.id)})).collect::<Vec<_>>();
                let next = skills.next().map(|_|offset + items.len());
                Ok(json!({"items":items,"nextOffset":next,"revision":snapshot.revision}))
            }).await
        }
        ExtensionAction::ImportDiscovered { id, expected_revision } => {
            let epoch = with_store(&state, |s| s.external_collaboration_epoch(None)).await?;
            let skill = extensions::skill_discover().await?.into_iter()
                .find(|skill| skill.issue.is_none() && skill.id == id)
                .ok_or_else(|| AppError::new("skill_missing","本机技能已变化，请重新发现技能。"))?;
            with_store(&state, move |s| s.external_collaboration_epoch(Some(epoch))).await?;
            let (snapshot,id)=extensions::import(app,&state,ExtensionKind::Skill,skill.path.into(),Some(expected_revision)).await?;
            Ok(json!({"id":id,"revision":snapshot.revision}))
        }
        ExtensionAction::List { kind, offset } => with_store(&state, move |s| {
            s.require_external_access()?;
            let catalog = s.snapshot()?;
            let mut filtered = catalog
                .extensions
                .iter()
                .filter(|entry| kind.is_none_or(|kind| entry.kind == kind))
                .skip(offset);
            let items = filtered.by_ref().take(PAGE_SIZE).map(summary).collect::<Vec<_>>();
            let next = filtered.next().map(|_| offset + items.len());
            Ok(json!({"revision":catalog.revision,"items":items,"nextOffset":next}))
        }).await,
        ExtensionAction::Inspect { id } => with_store(&state, move |s| {
            s.require_external_access()?;
            let catalog = s.snapshot()?;
            let entry = catalog
                .extensions
                .iter()
                .find(|entry| entry.id == id)
                .ok_or_else(|| AppError::new("extension_missing", "此项已移除。"))?;
            Ok(json!({
                "revision":catalog.revision,"item":summary(entry),
                "sourceUrl":entry.source_url,
                "tools":entry.tools.iter().map(|t| json!({"name":t.name,"readOnly":t.read_only})).collect::<Vec<_>>()
            }))
        }).await,
        ExtensionAction::Import { kind, path, expected_revision } => {
            let (snapshot, id) = extensions::import(app, &state, kind, path, Some(expected_revision)).await?;
            Ok(json!({"id":id,"revision":snapshot.revision}))
        }
        ExtensionAction::ImportGithub { url, expected_revision } => {
            let (snapshot, id) = extensions::import_github(app, &state, url, Some(expected_revision)).await?;
            Ok(json!({"id":id,"revision":snapshot.revision}))
        }
        ExtensionAction::ConnectHttp { name, url, bearer, expected_revision } => {
            let (snapshot, id) = extensions::connect(
                app, &state, name, Connection::Http { url, bearer }, Some(expected_revision)
            ).await?;
            Ok(json!({"id":id,"revision":snapshot.revision}))
        }
        ExtensionAction::ConnectStdio { name, command, args, env, expected_revision } => {
            let (snapshot, id) = extensions::connect(
                app, &state, name, Connection::Stdio { command, args, env }, Some(expected_revision)
            ).await?;
            Ok(json!({"id":id,"revision":snapshot.revision}))
        }
        ExtensionAction::SetEnabled { id, enabled, expected_revision } => {
            let snapshot = extensions::change(app, &state, id, Some(enabled), expected_revision, true).await?;
            Ok(json!({"revision":snapshot.revision,"enabled":enabled}))
        }
        ExtensionAction::Remove { id, expected_revision } => {
            let snapshot = extensions::change(app, &state, id, None, expected_revision, true).await?;
            Ok(json!({"revision":snapshot.revision}))
        }
        ExtensionAction::RemoveSkills { ids, expected_revision } => {
            let removed = ids.len();
            let snapshot = extensions::remove_skills(app, &state, ids, expected_revision, true).await?;
            Ok(json!({"revision":snapshot.revision,"removed":removed}))
        }
        ExtensionAction::Probe { id } => {
            let tool_count = extensions::probe(&state, id, true).await?;
            Ok(json!({"toolCount":tool_count}))
        }
    }
}
