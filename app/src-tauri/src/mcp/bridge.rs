//! 外部 stdio 桥只公布桌面当前允许的能力。禁止把调用者参数当作权限或进程身份。
use super::{agent_tools, connections, extensions, model_services, pipe};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::{Value, json};
use std::sync::OnceLock;

struct Bridge {
    pipe: pipe::Client,
}

pub(super) fn action_schema(name: &str, fields: &[(&str, Value)], required: &[&str]) -> Value {
    let mut properties = serde_json::Map::from_iter([("action".into(), json!({"const":name}))]);
    properties.extend(
        fields
            .iter()
            .map(|(key, value)| ((*key).into(), value.clone())),
    );
    object(
        Value::Object(properties),
        &std::iter::once("action")
            .chain(required.iter().copied())
            .collect::<Vec<_>>(),
    )
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

// 用同一张字段表生成目录和定位参数错误，避免工具只给命令名称、调用者只能猜参数。
pub(super) const COMMANDS: &[(&str, &[&str], &[&str])] = &[
    ("addProject", &["path"], &[]),
    ("createProject", &["title"], &[]),
    ("selectProject", &["projectId"], &[]),
    ("setProjectArchived", &["projectId", "archived"], &[]),
    ("deleteProject", &["projectId", "confirmed"], &[]),
    ("saveSession", &["session"], &[]),
    ("renameSession", &["sessionId", "title"], &[]),
    ("saveTeam", &["team"], &[]),
    ("deleteTeam", &["teamId"], &[]),
    ("saveTask", &["session", "task"], &[]),
    ("setSessionArchived", &["sessionId", "archived"], &[]),
    ("deleteSession", &["sessionId", "confirmedSessions"], &[]),
    ("setSessionProject", &["sessionId", "projectId"], &[]),
    ("openSession", &["sessionId"], &["origin"]),
    ("newChat", &[], &["projectId"]),
    ("navigate", &["view"], &[]),
    ("setSettingsTab", &["tab"], &[]),
    ("setTheme", &["theme"], &[]),
    ("setLanguage", &["language"], &[]),
    ("setReducedMotion", &["enabled"], &[]),
    ("setWindowCloseBehavior", &["behavior"], &[]),
    ("setDesktopTools", &["settings"], &[]),
    ("setMaxConcurrentRuns", &["limit"], &[]),
    ("setAccountLabel", &["id", "label"], &[]),
    ("setAccountEnabled", &["id", "enabled"], &[]),
    ("setToolEnabled", &["runtimeId", "enabled"], &[]),
    ("assignToolModels", &["assignment"], &[]),
    ("assignProviderTools", &["providerId", "runtimeIds"], &[]),
    ("configureModel", &["settings"], &[]),
];

fn command_schema(fields: &Value) -> Value {
    let choices = COMMANDS
        .iter()
        .map(|(name, required, optional)| {
            let mut properties = json!({"type":{"const":name}});
            for key in required.iter().chain(*optional) {
                properties[key] = match (*name, *key) {
                    ("setDesktopTools", "settings") => fields[*key]["oneOf"][0].clone(),
                    ("configureModel", "settings") => fields[*key]["oneOf"][1].clone(),
                    ("newChat", "projectId") => json!({"type":["string","null"]}),
                    ("setSessionProject", "projectId") => {
                        json!({"type":"string","description":"传空字符串取消项目关联。"})
                    }
                    _ => fields[*key].clone(),
                };
            }
            let mut keys = vec!["type"];
            keys.extend_from_slice(required);
            object(properties, &keys)
        })
        .collect::<Vec<_>>();
    json!({"type":"object","oneOf":choices})
}

pub(super) fn tool(name: &'static str, description: &'static str, schema: Value) -> Tool {
    Tool::new(
        name,
        description,
        schema.as_object().expect("工具契约为固定对象").clone(),
    )
}

/// 目录只依赖权限档位。调用时仍向桌面重新确认权限，不重复构造整份参数表。
pub(super) fn available(write: bool) -> &'static [Tool] {
    static READ: OnceLock<Vec<Tool>> = OnceLock::new();
    static WRITE: OnceLock<Vec<Tool>> = OnceLock::new();
    (if write { &WRITE } else { &READ }).get_or_init(|| tools(write))
}

fn tools(write: bool) -> Vec<Tool> {
    let id = json!({"type":"string","minLength":1});
    let offset = json!({"type":"integer","minimum":0});
    let obj = json!({"type":"object"});
    let empty = object(json!({}), &[]);
    let session = object(json!({"sessionId":id,"before":offset}), &["sessionId"]);
    let member = json!({
        "type":"object","description":"成员配置与 hanaloom_state 返回的会话成员一致，id 使用独立 UUID",
        "required":["id","name","runtime","prompt","reasoning","permission"],
        "properties":{"id":{"type":"string","format":"uuid"},"name":{"type":"string","minLength":1,"maxLength":40},
            "runtime":id,"prompt":{"type":"string","maxLength":12000},"reasoning":{"enum":["officialDefault","toolDefault","none","minimal","low","medium","high","xhigh","max","ultra","enabled","disabled"],"default":"officialDefault"},
            "permission":{"enum":["readOnly","workspace","full"]},"bindings":{"type":"array","items":object(json!({"kind":{"const":"skill"},"id":id}),&["kind","id"])},
            "mcpIds":{"type":["array","null"],"uniqueItems":true,"items":id,"description":"不填沿用全局启用项，空数组关闭所有外接 MCP"},
            "model":{"type":["object","null"],"properties":{"providerId":id,"modelId":id}},
            "nativeModel":{"type":["object","null"],"properties":{"runtimeId":id,"profileId":id,"modelId":id}}}
    });
    let roster = json!({"type":"array","items":member});
    let prompt_mode = json!({"enum":["inherit","append","replace"]});
    let preset = json!({"type":"object","properties":{"shared":{"type":"string","maxLength":12000},
        "modes":{"type":"object","additionalProperties":prompt_mode}}});
    let layer = json!({"type":"object","properties":{"mode":prompt_mode,"text":{"type":"string","maxLength":12000}}});
    let prompts = json!({"type":"object","properties":{"shared":layer,"members":{"type":"object","additionalProperties":layer}}});
    let mut tools = vec![
        tool(
            "hanaloom_state",
            "summary 查权限、版本与导航。running 列出进行中的单聊和团队成员，用 sessionId、rootRunId 跟进整组，用 runId 跟进个人。sessions、tasks 和 teams 用 offset 分页，传 sessionId 或 teamId 读完整配置。presets 读预设，传 providerId 查匹配。prompt 用 member 和可选 preset、prompts 预览提示词。window 查窗口、输入和未保存状态。省略 view 返回完整配置及最近 50 个会话。",
            object(
                json!({"offset":offset,"view":{"enum":["all","summary","running","projects","sessions","teams","tasks","models","presets","settings","prompt","window"]},
                "sessionId":id,"teamId":id,"providerId":id,"member":member,"preset":preset,"prompts":prompts}),
                &[],
            ),
        ),
        tool(
            "hanaloom_agent_flow",
            "按根运行号读取交互方向、时间与当前等待关系，使用 before 或 after 翻页",
            object(
                json!({"runId":id,"before":offset,"after":offset}),
                &["runId"],
            ),
        ),
        tool(
            "hanaloom_conversation",
            "page 读会话与运行。results 带根 runId 只读本次方案和最终答复，也可直接给 resultRunId。activity 查成员、分工与进度。posts 带根 runId 查看群聊，用 nextAfter 续读。locate 用消息 sequence 定位，deleteScope 列出删除影响。",
            object(
                json!({"sessionId":id,"before":offset,"resultRunId":id,"runId":id,"after":offset,"sequence":offset,
                    "view":{"enum":["page","results","activity","posts","locate","deleteScope"]}}),
                &["sessionId"],
            ),
        ),
        tool(
            "hanaloom_conversation_search",
            "搜索会话及消息",
            object(
                json!({"query":id,"cursor":obj,"archived":{"type":"boolean"},"sessions":{"type":"array","items":id,"uniqueItems":true}}),
                &["query"],
            ),
        ),
        tool(
            "hanaloom_conversation_export",
            "按章节导出会话 Markdown",
            object(
                json!({"sessionId":id,"sections":{"type":"array","items":{"enum":["summary","sources","deliveries"]}},"cursor":object(json!({"offset":offset,"digest":id}),&["offset","digest"])}),
                &["sessionId"],
            ),
        ),
        tool(
            "hanaloom_conversation_image",
            "读取会话中的一张图片",
            object(json!({"runId":id,"imageId":id}), &["runId", "imageId"]),
        ),
        tool(
            "hanaloom_run",
            "inspect 查运行、消息、前后记录和用量。preview 查实时输出。activity 分页查工具名称和成败，用 nextAfter 续读，不含命令和原始输出。",
            object(
                json!({"runId":id,"view":{"enum":["inspect","preview","activity"]},"after":offset}),
                &["runId"],
            ),
        ),
        tool(
            "hanaloom_usage_overview",
            "查看 Agent 用量概览。传 sessionId 时仅返回该会话及协作者的模型用量与实际耗时",
            object(json!({"sessionId":id}), &[]),
        ),
        tool(
            "hanaloom_workspace",
            "查看项目、目录、文件或改动。目录从空路径开始，diff 用 path 和 group，turnFile 用 runId、path 和 source。",
            object(
                json!({"sessionId":id,"root":id,"query":object(json!({"kind":{"enum":["roots","directory","file","turnChanges","turnFile","changes","diff"]},
                    "path":{"type":"string"},"offset":offset,"runId":id,"source":{"type":"boolean"},"group":{"enum":["staged","unstaged","untracked","conflict"]}}),&["kind"])}),
                &["sessionId", "query"],
            ),
        ),
        tool(
            "hanaloom_control_history",
            "读取会话中的页面和桌面操作记录",
            session,
        ),
        tool(
            "hanaloom_web_page",
            "读取会话中已引用的网页",
            object(json!({"runId":id,"sourceId":id}), &["runId", "sourceId"]),
        ),
        tool(
            "hanaloom_diagnostics",
            "读取应用脱敏诊断摘要",
            empty.clone(),
        ),
        agent_tools::definition(write),
        extensions::definition(write),
    ];
    tools.extend(connections::definitions(write));
    let mut studio = json!({"sessionId":id,"query":object(json!({
        "kind":{"enum":["versions","compare","inspect","history","replay","decisions","analysis"]},"base":id,"source":id,"path":id,
        "runId":id,"before":offset,"after":offset,"overview":{"type":"boolean"}
    }),&["kind"])});
    if write {
        studio["expectedRevision"] = offset.clone();
        studio["action"] = object(
            json!({
                "kind":{"enum":["parallel","combine","checkpoint","track","fork","restore","remember","acknowledge","forget","revisit"]},"goal":id,"title":id,"base":id,"stamp":id,
                "id":id,"runId":id,"observation":id,"requestId":{"type":"string","format":"uuid"},"text":id,
                "draft":object(json!({"choice":id,"reason":id,"alternative":{"type":"string"},
                    "rule":object(json!({"kind":{"enum":["changed","present","contains","below","above","date"]},
                        "path":id,"text":id,"pointer":{"type":"string"},"threshold":{"type":"number"},"at":{"type":"string","format":"date-time"}
                    }),&["kind"])
                }),&["choice","reason","alternative","rule"]),
                "source":id,"automatic":{"type":"boolean"},"enabled":{"type":"boolean"},"pick":obj,
                "choices":{"type":"array","minItems":2,"items":object(json!({
                    "model":member["properties"]["model"],"nativeModel":member["properties"]["nativeModel"],
                    "direction":{"type":"string"}
                }),&[])},
                "picks":{"type":"array","minItems":1,"items":object(json!({
                    "source":id,"path":id,"before":{"type":["string","null"]},"after":{"type":["string","null"]},
                    "hunks":{"type":"array","items":obj}
                }),&["source","path","before","after"])}
            }),
            &["kind"],
        );
    }
    let description = if write {
        concat!(
            "创作工作台。query.kind 为 versions、compare（base 与 source 用版本 id 或 current）、inspect（另传 path）、history（before）、replay（runId、after）、decisions（overview 为 true 时附其他会话待复查条数）、analysis（可选 runId，按同版表态和公开原文分析分歧）。",
            "写操作传 expectedRevision 与 action。parallel 用 goal 和 choices，每项指定 model 或 nativeModel，可选 direction，模型在可写副本中运行。combine 用 title、base、compare 的 stamp 和 picks（逐项传 source、path、before、after，可选取 inspect 的 hunks），生成副本。",
            "checkpoint 用 title，可选 automatic。track 用 enabled。fork 用 title、source。restore 传 current 底稿的 stamp 和单个历史 pick，先留存节点再修改当前文件。",
            "remember 用 draft，新增可传原讨论 runId，编辑只加 id。acknowledge 用 id 与 observation。forget 用 id。用户明确要求复议时 revisit 传 id、text 和 requestId，发送到原会话。"
        )
    } else {
        "查看创作工作台。query.kind 为 versions、compare（base 与 source 用版本 id 或 current）、inspect（另传 path）、history（before）、replay（runId、after）、decisions（overview 为 true 时附其他会话待复查条数）、analysis（可选 runId，按同版表态和公开原文分析分歧）。"
    };
    tools.push(tool(
        "hanaloom_studio",
        description,
        object(studio, &["sessionId"]),
    ));
    if write {
        tools.extend(model_services::tools());
        let settings = json!({"oneOf":[object(json!({"hanaloomTools":{"type":"boolean"},"builtinBrowser":{"type":"boolean"},
            "browserControl":{"type":"boolean"},"desktopControl":{"type":"boolean"}}),&["hanaloomTools","builtinBrowser","browserControl","desktopControl"]),
            object(json!({"providerId":id,"modelId":id,"contextWindow":{"type":["integer","null"]},"imageInput":{"type":["boolean","null"]},
                "presetId":{"type":["string","null"]},"matchPrefixAliases":{"type":["boolean","null"]}}),&["providerId","modelId"])]});
        let task = json!({"type":"object","required":["sessionId","mode","goal","collaborators","startMembers"],"properties":{
            "sessionId":{"type":"string","format":"uuid","description":"与 session.id 相同"},
            "mode":{"enum":hanaloom_core::TaskMode::ALL,
                "description":"头脑风暴独立构思、成员互不可见，不设主持人。讨论方案由全员认可同一版建议后直接交付，不制作。讨论后制作全员认可后等用户确认。团队创作、Agent 集群、单 Agent 可直接交付"},
            "goal":{"type":"string","minLength":1,"maxLength":20000},"teamName":{"type":["string","null"]},
            "hostId":{"type":["string","null"],"format":"uuid","description":"可选，传新 UUID 自动添加独立主持人，或指定已配置的主持人 ID。主持人另计，单 Agent 不可用。"},
            "startMembers":{"type":"array","uniqueItems":true,"items":id,"description":"本次启动的成员 ID，空数组只保存。10 名及以上工作成员用 swarm。"},
            "preset":preset,"prompts":prompts,"collaborators":roster}});
        let mut fields = json!({"path":id,"projectId":id,"sessionId":id,"archived":{"type":"boolean"},
                "confirmed":{"type":"boolean"},"confirmedSessions":{"type":"array","items":id,"uniqueItems":true},
                "title":id,"view":{"enum":["chat","sessions","tasks","teams","overview"]},
                "origin":{"type":"object","properties":{"view":{"enum":["chat","sessions","tasks","teams","overview"]},"sessionId":{"type":["string","null"]},"draftId":{"type":["string","null"]}}},
                "tab":{"enum":["models","accounts","runtimes","mcp","skill","controls","appearance",null]},
                "theme":{"enum":["light","dark","system"]},"language":{"enum":["system","zh-CN","en"]},
                "behavior":{"enum":["ask","exit","background"]} });
        for group in [
            json!({                "limit":{"type":"integer","minimum":1,"maximum":hanaloom_core::MAX_CONCURRENT_RUNS},
                "enabled":{"type":"boolean"},"id":id,"label":object(json!({"name":{"type":"string"},"tags":{"type":"array","items":id}}),&["name","tags"]),
                "runtimeId":id,"runtimeIds":{"type":"array","items":id},"providerId":id,
                "assignment":object(json!({"runtimeId":id,"providerIds":{"type":"array","items":id}}),&["runtimeId","providerIds"]),
                "settings":settings}),
            json!({                "team":{"type":"object","required":["id","name","members"],"properties":{
                    "id":{"type":"string","format":"uuid"},"name":{"type":"string","minLength":1,"maxLength":80},
                    "projectId":{"type":"string"},"preset":preset,
                    "members":{"type":"array","minItems":1,"maxItems":400,"items":member,"description":"保存候选成员，不启动任何人"}}},
                "teamId":id,
                "session":{"type":"object","required":["id","title","members","projectId","archived"],"properties":{
                    "id":{"type":"string","format":"uuid"},"title":id,"projectId":{"type":"string"},"archived":{"type":"boolean"},
                    "members":{"type":"array","minItems":1,"maxItems":1,"items":member}}},
                "task":task}),
        ] {
            fields
                .as_object_mut()
                .unwrap()
                .extend(group.as_object().unwrap().clone());
        }
        tools.extend([
            tool("hanaloom_show_window","空参数显示主窗口。hide 收起到托盘，requestClose 走桌面关闭流程。提供会话、根运行、提案编号和版本时，定位已全员认可的方案，等待用户点击确认。不会直接开始制作。",json!({"type":"object","oneOf":[empty,object(json!({"action":{"enum":["show","hide","requestClose"]}}),&["action"]),object(json!({"sessionId":id,"runId":id,"proposal":offset,"expectedRevision":offset}),&["sessionId","runId","proposal","expectedRevision"])]})),
            tool("hanaloom_start_task","按版本启动已有任务及用户选定的成员，同一任务只启动一次",object(json!({"sessionId":id,"expectedRevision":offset}),&["sessionId","expectedRevision"])),
            tool("hanaloom_mutate","使用 hanaloom_state 的 revision。addProject 接入已有目录，createProject 按 title 在用户 Hanaloom/Projects 下新建独立目录，回执的 activeProjectId 可用于后续任务。saveTeam 保存团队，saveTask 传 session 和 task，另用 hanaloom_start_task 启动。讨论类全员只读。deleteSession 先用 deleteScope 核对 confirmedSessions。未关联会话的 session.projectId 填空字符串。",object(json!({
                "expectedRevision":offset,"command":command_schema(&fields)
            }),&["expectedRevision","command"])),
            tool("hanaloom_send_message","发送原文和图片，或用 retryOf 和新请求号重试。团队运行中，feedbackRunId 指定根运行，仅支持文字。加 queueAction=enqueue 可排队，正常完成后依次发送。操作已有待发消息用原 requestId 和当前根运行，不带正文，insert 立即插入，remove 移除，send 在空闲时手动发送。仅传 feedbackRunId 和正文会立即插入。结束后省略这两个控制字段可在原会话续改。有主持人时只发给主持人，否则分别发给原成员。重传沿用 requestId。",object(json!({
                "sessionId":id,"requestId":{"type":"string","format":"uuid"},"expectedRevision":offset,"text":{"type":"string"},
                "retryOf":id,"feedbackRunId":id,"queueAction":{"enum":["enqueue","insert","remove","send"]},"images":{"type":"array","items":object(json!({"name":id,"data":id}),&["name","data"])}
            }),&["sessionId","requestId","expectedRevision"])),
            tool("hanaloom_stop_conversation","默认只停止指定成员。group 为 true 时停止本轮全部成员",object(json!({"sessionId":id,"runId":id,"group":{"type":"boolean"}}),&["sessionId","runId"])),
            tool("hanaloom_workspace_action","openProjectFolder 打开指定项目目录。其他操作需 sessionId。initialize 和 createBranch 传 branch，reveal 用 path，undoFile 和 undoTurn 需 runId。",object(json!({"sessionId":id,"projectId":id,
                "action":object(json!({"kind":{"enum":["openProjectFolder","reveal","initialize","createBranch","undoFile","undoTurn"]},
                "path":{"type":"string"},"root":{"type":["string","null"]},"branch":id,"runId":id}),&["kind"])}),&["projectId","action"])),
        ]);
    } else {
        tools.push(model_services::balance_definition());
    }
    // 每项只公布本操作接受的参数。仅查看时不传写入字段及其说明。
    let actions = |names: &[&str]| {
        let names = if write { names } else { &names[..1] };
        object(json!({"action":{"enum":names}}), &["action"])
    };
    let mut search = actions(&["inspect"]);
    let mut update = actions(&["inspect", "check"]);
    let mut catalog = actions(&["check"]);
    if write {
        let settings = object(
            json!({"provider":{"enum":["mwmbl","searxng","deepseek"]},"baseUrl":{"type":"string"},
                "key":{"type":"string","writeOnly":true},"clearKey":{"type":"boolean"}}),
            &["provider", "baseUrl"],
        );
        let rev = ("expectedRevision", offset.clone());
        search = json!({"type":"object","oneOf":[search,
            action_schema("save",&[rev.clone(),("settings",settings)],&["expectedRevision","settings"]),
            action_schema("verify",&[("connectionId",id.clone())],&["connectionId"]),
            action_schema("remove",std::slice::from_ref(&rev),&["expectedRevision"])]});
        update = json!({"type":"object","oneOf":[update,
            action_schema("setAutomatic",&[("enabled",json!({"type":"boolean"}))],&["enabled"]),
            object(json!({"action":{"enum":["remindLater","download","cancel","requestInstall"]},
                "operationId":id}), &["action","operationId"])]});
        catalog = json!({"type":"object","oneOf":[catalog,
            action_schema("apply",&[rev.clone(),("digest",id.clone())],&["expectedRevision","digest"]),
            action_schema("rollback",&[rev],&["expectedRevision"])]});
    }
    tools.extend([
        tool(
            "hanaloom_guide",
            "查看或打开使用指南",
            actions(&["inspect", "open", "close", "tour"]),
        ),
        tool(
            "hanaloom_run_cache",
            "检查或清理运行缓存",
            actions(&["inspect", "clean"]),
        ),
        tool("hanaloom_search_settings", "查看或修改搜索设置", search),
        tool("hanaloom_app_update", "查询应用更新状态或管理更新", update),
        tool(
            "hanaloom_preset_catalog",
            "检查模型预设，应用或回滚已验证的版本",
            catalog,
        ),
    ]);
    for (name, description) in [
        ("hanaloom_browser", "读取或操作会话已授权的页面"),
        ("hanaloom_desktop_control", "读取或操作会话已授权的桌面窗口"),
    ] {
        let state = object(
            json!({"sessionId":id,"operation":{"const":"state"}}),
            &["sessionId", "operation"],
        );
        if !write {
            tools.push(tool(name, description, state));
            continue;
        }
        let operation = if name == "hanaloom_browser" {
            object(
                json!({"action":{"enum":["open","observe","click","select","scroll"]},"url":id,
                "target":{"enum":["builtin","edge","chrome"]},"position":offset,"observation":id,"element":offset,
                "value":{"type":"string"},"down":{"type":"boolean"}}),
                &["action"],
            )
        } else {
            object(
                json!({"action":{"enum":["observe","capture","clickAt","invoke","setText","scroll"]},
                "observation":id,"element":offset,"x":offset,"y":offset,"value":{"type":"string"},"down":{"type":"boolean"}}),
                &["action"],
            )
        };
        tools.push(tool(
            name,
            description,
            json!({"type":"object","oneOf":[state,
            object(json!({"sessionId":id,"operation":{"const":"act"},"revision":id,"requestId":id,
                "action":operation}),&["sessionId","operation","revision","requestId","action"]),
            object(json!({"sessionId":id,"operation":{"const":"revoke"},"revision":id,
                "stop":{"type":"boolean"}}),&["sessionId","operation","revision","stop"])]}),
        ));
    }
    tools
}

impl ServerHandler for Bridge {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("Hanaloom", env!("CARGO_PKG_VERSION")))
    }
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let access = self
            .pipe
            .call("capabilities", json!({}))
            .await
            .map_err(|e| ErrorData::invalid_request(e.message, Some(json!({"code":e.code}))))?;
        Ok(ListToolsResult::with_all_items(
            available(access == "collaborate").to_vec(),
        ))
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = Value::Object(request.arguments.unwrap_or_default());
        if request.name == "capabilities" {
            return Err(ErrorData::invalid_params("未知工具。", None));
        }
        let reply = match self.pipe.call(&request.name, args).await {
            Ok(mut value) => {
                let image = value.as_object_mut().and_then(|v| v.remove("image"));
                let mut reply = CallToolResult::structured(value);
                if let Some(image) = image {
                    let (Some(data), Some(mime)) =
                        (image["data"].as_str(), image["mimeType"].as_str())
                    else {
                        return Err(ErrorData::internal_error("图片缺少数据或类型。", None));
                    };
                    reply.content.push(ContentBlock::image(data, mime));
                }
                reply
            }
            Err(error) => {
                CallToolResult::structured_error(json!({"code":error.code,"message":error.message}))
            }
        };
        Ok(reply.into())
    }
}

pub fn bridge_main(config: &tauri::utils::config::Config) -> i32 {
    let Ok(pipe) = pipe::Client::new(config) else {
        return 2;
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    let ok = runtime.block_on(async {
        let (input, output) = rmcp::transport::stdio();
        let transport = rmcp::transport::async_rw::AsyncRwTransport::new(input, output)
            .with_max_line_length(pipe::REQUEST_LIMIT);
        match (Bridge { pipe }).serve(transport).await {
            Ok(service) => service.waiting().await.is_ok(),
            Err(_) => false,
        }
    });
    runtime.shutdown_background();
    i32::from(!ok)
}
