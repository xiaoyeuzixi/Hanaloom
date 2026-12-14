use super::ChatService;
use crate::browser_tool::{BrowserHost, BrowserLease, PreviewStep, ProjectPreview};
use crate::{desktop_tool::supports_visual_observation, extensions::mcp, research};
use base64::{Engine, engine::general_purpose::STANDARD};
use hanaloom_core::{
    AppError, ChatImageData, ChatRun, PermissionMode, SearchEvidence, desktop::DesktopAction,
};
use rmcp::model::Tool;
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

struct ServiceTool {
    server: String,
    service_name: String,
    tool: Tool,
}

pub(super) struct AvailableTools {
    services: Vec<ServiceTool>,
    network: bool,
    browser: Option<PageLease>,
    shared_page: bool,
    preview_root: Option<std::path::PathBuf>,
    desktop: Option<DesktopLease>,
    desktop_writable: bool,
    desktop_images: bool,
}

pub(super) struct ToolReply {
    pub text: String,
    pub frame: Option<(Option<String>, ChatImageData)>,
}

/// 只保留活跃成员最近一次涉及写请求的联调摘要。不同版本和测试数据可能不同，
/// 该信息只帮助队友判断是否需要复核，不缓存动作、不代替业务断言。
pub(super) struct ProjectCheck {
    at: std::time::Instant,
    project: String,
    summary: Value,
}

impl ProjectCheck {
    fn from_receipt(run: &ChatRun, preview: &ProjectPreview, receipt: &Value) -> Option<Self> {
        let mut requests = Vec::new();
        for item in receipt["network"].as_array()? {
            let method = item["method"].as_str()?;
            if !matches!(method, "POST" | "PUT" | "DELETE" | "PATCH") {
                continue;
            }
            let status = item["status"].as_u64()?;
            let result = format!("{method} {status}");
            if !requests.contains(&result) {
                requests.push(result);
            }
            if requests.len() == 4 {
                break;
            }
        }
        if requests.is_empty() || run.project_id.is_empty() {
            return None;
        }
        Some(Self {
            at: std::time::Instant::now(),
            project: run.project_id.clone(),
            summary: json!({
                "member":run.member.name,
                "width":preview.width,
                "responses":requests
            }),
        })
    }
}

impl ChatService {
    pub(super) fn recent_checks(&self, run: &ChatRun, result: &mut Value) {
        if run.independent {
            return;
        }
        let Ok(jobs) = self.jobs.lock() else { return };
        let mut checks = jobs
            .iter()
            .filter(|(id, job)| **id != run.id && job.root == run.root_run())
            .filter_map(|(_, job)| job.project_check.as_ref())
            .filter(|c| c.project == run.project_id && c.at.elapsed().as_secs() < 180)
            .collect::<Vec<_>>();
        if checks.is_empty() {
            return;
        }
        checks.sort_unstable_by_key(|c| std::cmp::Reverse(c.at));
        result["recentChecks"] = Value::Array(
            checks
                .iter()
                .take(4)
                .map(|c| {
                    let mut data = c.summary.clone();
                    data["secondsAgo"] = json!(c.at.elapsed().as_secs());
                    data
                })
                .collect(),
        );
    }
}

pub(super) struct PageLease {
    pub host: std::sync::Arc<dyn BrowserHost>,
    pub session: String,
    pub lease: BrowserLease,
    pub run: String,
}
impl Drop for PageLease {
    fn drop(&mut self) {
        self.host.release_run(&self.session, &self.lease, &self.run);
    }
}

struct DesktopLease {
    host: std::sync::Arc<dyn crate::desktop_tool::DesktopHost>,
    session: String,
    lease: String,
    run: String,
}
impl Drop for DesktopLease {
    fn drop(&mut self) {
        self.host.release_run(&self.session, &self.lease, &self.run);
    }
}

pub(super) fn stopped() -> AppError {
    AppError::new("cancelled", "本轮调用已停止。")
}

fn preview_request(args: &Map<String, Value>) -> Result<ProjectPreview, AppError> {
    let invalid = || {
        AppError::new(
            "browser_action",
            "请使用已有 HTML 入口的项目相对路径，可附查询参数，如 index.html?t=3。不能访问隐藏目录或项目外路径。",
        )
    };
    let entry = match args.get("entry") {
        Some(v) => v.as_str().ok_or_else(invalid)?.trim(),
        None => "index.html",
    };
    let entry = entry
        .strip_prefix("./")
        .or_else(|| entry.strip_prefix(".\\"))
        .unwrap_or(entry);
    let path = entry.split(['?', '#']).next().ok_or_else(invalid)?;
    if entry.len() > 2048
        || entry.contains(char::is_control)
        || !matches!(path.rsplit_once('.'), Some((_, ext)) if ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
        || path.split(['/', '\\']).any(|p| {
            p.is_empty() || p.starts_with('.') || p.ends_with([' ', '.']) || p.contains(':')
        })
    {
        return Err(invalid());
    }
    let local_port = args
        .get("localPort")
        .filter(|v| !v.is_null())
        .map(|v| {
            v.as_u64()
                .or_else(|| v.as_str()?.trim().parse().ok())
                .filter(|p| (1024..=65535).contains(p))
                .map(|p| p as u16)
                .ok_or_else(|| {
                    AppError::new(
                        "browser_action",
                        "localPort 只填本项目服务在 127.0.0.1 监听的端口号（1024–65535），静态预览请省略。",
                    )
                })
        })
        .transpose()?;
    let dimension = |key, default| {
        args.get(key)
            .filter(|v| !v.is_null())
            .map_or(Ok(default), |v| {
                v.as_u64()
                    .or_else(|| v.as_str()?.trim().parse().ok())
                    .filter(|n| (1..=4096).contains(n))
                    .map(|n| n as u32)
                    .ok_or_else(|| {
                        AppError::new("browser_viewport", "预览宽高请填 1–4096 像素的整数。")
                    })
            })
    };
    let steps = match args.get("steps") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(text)) => serde_json::from_str::<Vec<Value>>(text).map_err(|_| {
            AppError::new(
                "browser_action",
                "steps 请传 JSON 数组，如 [{\"action\":\"click\",\"selector\":\"#start\"}]。",
            )
        })?,
        _ => {
            return Err(AppError::new(
                "browser_action",
                "steps 请传操作数组，预览初始状态时可省略。",
            ));
        }
    };
    if steps.len() > 12 {
        return Err(AppError::new(
            "browser_action",
            "本次未执行。steps 最多 12 步，每次从页面初始状态开始。",
        ));
    }
    let mut delay = 0_u64;
    let mut parsed = Vec::with_capacity(steps.len());
    for (index, mut item) in steps.into_iter().enumerate() {
        let invalid_step = |hint: &str| {
            AppError::new(
                "browser_action",
                &format!("本次未执行。steps 第 {} 步需要修正。{hint}", index + 1),
            )
        };
        // 模型常把滑块值写成数字，或给每一步都附上其余动作的空字段。
        if let Some(fields) = item.as_object_mut() {
            fields.retain(|_, value| !value.is_null());
            if fields.get("action").and_then(Value::as_str) == Some("fill")
                && let Some(value @ Value::Number(_)) = fields.get_mut("value")
            {
                *value = Value::String(value.to_string());
            }
            if fields.get("action").and_then(Value::as_str) == Some("wait")
                && let Some(ms) = fields
                    .get("ms")
                    .and_then(Value::as_str)
                    .and_then(|s| s.trim().parse::<u32>().ok())
            {
                fields.insert("ms".into(), json!(ms));
            }
        }
        let hint = match item["action"].as_str() {
            Some("wait") => r#"等待只需 {"action":"wait","ms":500}。"#,
            Some("click") => r##"点击只需 {"action":"click","selector":"#start"}。"##,
            Some("fill") => r##"填值只需 {"action":"fill","selector":"#level","value":"5"}。"##,
            Some("press") => {
                r##"按键只需 {"action":"press","selector":"#level","key":"ArrowRight"}。"##
            }
            _ => "action 可选 click、fill、press、wait，滑块用 fill。",
        };
        let step = serde_json::from_value::<PreviewStep>(item).map_err(|_| invalid_step(hint))?;
        let selector = match &step {
            PreviewStep::Wait { ms } => {
                delay += u64::from(*ms);
                if delay > 6000 {
                    return Err(invalid_step("等待合计最多 6000 毫秒，请缩短 ms。"));
                }
                parsed.push(step);
                continue;
            }
            PreviewStep::Click { selector, .. } => selector,
            PreviewStep::Fill { selector, value }
                if value.len() <= 256 && !value.contains('\0') =>
            {
                selector
            }
            PreviewStep::Press { selector, key, .. }
                if matches!(
                    key.as_str(),
                    "ArrowLeft"
                        | "ArrowRight"
                        | "ArrowUp"
                        | "ArrowDown"
                        | "Enter"
                        | "Space"
                        | "Home"
                        | "End"
                        | "Tab"
                        | "Escape"
                ) =>
            {
                selector
            }
            PreviewStep::Press { .. } => {
                return Err(invalid_step(
                    "key 请用 ArrowLeft、ArrowRight、ArrowUp、ArrowDown、Enter、Space、Home、End、Tab 或 Escape。",
                ));
            }
            _ => return Err(invalid_step("value 要求至多 256 字节，不能含空字符。")),
        };
        if selector.trim().is_empty() || selector.len() > 160 || selector.contains(char::is_control)
        {
            return Err(invalid_step(
                "selector 请填非空 CSS 选择器，至多 160 字节。",
            ));
        }
        parsed.push(step);
    }
    Ok(ProjectPreview {
        entry: entry.into(),
        local_port,
        width: dimension("width", 1440)?,
        height: dimension("height", 960)?,
        orbit: args.get("orbit") == Some(&Value::Bool(true)),
        save: args.get("deliverPng") == Some(&Value::Bool(true)),
        image: args.get("image") != Some(&Value::Bool(false)),
        steps: parsed,
    })
}

impl AvailableTools {
    pub(super) fn call_label(&self, name: &str) -> String {
        let label = match name {
            "web_search" => "联网搜索",
            "web_read" => "读取网页正文",
            "browser_page" => "操作浏览器页面",
            "project_preview" => "预览网页",
            "desktop_window" => "操作桌面窗口",
            _ => {
                if let Some(tool) = self.resolve(name) {
                    return format!("正在调用 {} · {}", tool.service_name, tool.tool.name);
                }
                "未识别的工具"
            }
        };
        format!("正在{label}…")
    }

    pub(super) fn load(
        service: &ChatService,
        run: &ChatRun,
        network: bool,
        browser: Option<PageLease>,
        desktop_session: Option<String>,
        shared_page: bool,
    ) -> Result<Self, AppError> {
        let definitions = service.with_store(|store| {
            store
                .enabled_mcp_extensions()?
                .into_iter()
                .filter(|entry| {
                    run.member
                        .mcp_ids
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&entry.id))
                })
                .map(|entry| Ok((store.extension_content(&entry.id)?, entry)))
                .collect::<Result<Vec<_>, AppError>>()
        })?;
        let full_permission = run.member.permission == PermissionMode::Full;
        let mut services = Vec::new();
        for (definition, entry) in definitions {
            let tools: Vec<Tool> = serde_json::from_str(&definition)
                .map_err(|_| AppError::new("mcp_schema", "无法读取已连接服务的工具定义。"))?;
            for tool in tools {
                if mcp::info(&tool).read_only || full_permission {
                    services.push(ServiceTool {
                        server: entry.id.clone(),
                        service_name: entry.name.clone(),
                        tool,
                    });
                }
            }
        }
        let desktop = service
            .desktop
            .as_ref()
            .zip(desktop_session)
            .and_then(|(host, session)| {
                host.lease(&session).map(|lease| DesktopLease {
                    host: host.clone(),
                    session,
                    lease,
                    run: run.id.clone(),
                })
            });
        let preview_root = if service.browser.is_some()
            && network
            && run.member.permission != PermissionMode::ReadOnly
            && !run.project_id.is_empty()
        {
            service.with_store(|store| {
                Ok(store
                    .dispatch_snapshot()?
                    .projects
                    .iter()
                    .find(|p| p.id == run.project_id)
                    .map(|p| std::path::PathBuf::from(&p.path)))
            })?
        } else {
            None
        };
        Ok(Self {
            services,
            network,
            browser,
            shared_page,
            preview_root,
            desktop,
            desktop_writable: full_permission,
            desktop_images: supports_visual_observation(run)
                && run.images.len() < hanaloom_core::TURN_IMAGES,
        })
    }

    pub(super) fn catalog(&self) -> Vec<Value> {
        use super::native_tools::tool;
        let mut tools = Vec::new();
        if self.network {
            tools.push(tool(
                "web_search",
                "搜索网页并返回来源",
                json!({"query":{"type":"string"}}),
                &["query"],
            ));
            tools.push(tool(
                "web_read",
                "读取指定网页的正文",
                json!({"url":{"type":"string"}}),
                &["url"],
            ));
        }
        if self.preview_root.is_some() {
            tools.push(tool(
                "project_preview",
                "在临时 Chromium 中检查已有 HTML。默认静态预览。联调 API 时先启动本项目的测试服务，再传 localPort，表单和同源请求会真实执行。用 steps 连续操作，核对 observations、network、layout 和 errors。只测功能传 image=false，无需另写测试页面。downloads 仅列下载文件名。",
                json!({"entry":{"type":"string","default":"index.html","description":"项目相对路径，可带页面支持的 ?t=3 或 #scene；不支持隐藏目录。"},
                    "localPort":{"type":"integer","minimum":1024,"maximum":65535,"description":"本项目测试服务的端口，如 8765。仅 http://127.0.0.1，默认请求 /，须与项目 index.html 内容一致。仅用临时测试数据，服务状态在调用间保留。"},
                    "width":{"type":"integer","minimum":1,"maximum":4096,"default":1440},
                    "height":{"type":"integer","minimum":1,"maximum":4096,"default":960},
                    "image":{"type":"boolean","default":true,"description":"只检查控件值、文字、溢出、报错或下载时传 false，跳过截图。美术复核保留默认值即可。"},
                    "deliverPng":{"type":"boolean","default":false,"description":"仅当用户明确要求交付 PNG 文件时启用，另存到项目 review/。普通检查、审查和查看画面请省略。"},
                    "orbit":{"type":"boolean","description":"实际验证三维拖动和滚轮缩放。"},
                    "steps":{"type":"array","maxItems":12,"description":"按顺序使用 CSS 选择器。例 [{\"action\":\"click\",\"selector\":\"#start\"},{\"action\":\"wait\",\"ms\":600}]。fill 设置输入框、滑块或原生下拉框的 value，press 操作方向键、Enter 等，等待合计最多 6000ms。","items":{"type":"object","properties":{
                        "action":{"enum":["click","fill","press","wait"],"type":"string"},"selector":{"type":"string","maxLength":160},
                        "confirm":{"type":"boolean","description":"仅在项目测试页的 click 或 press 步骤中，明确要同意该动作触发的首个原生 confirm 弹窗时填 true。默认取消并报告。"},
                        "value":{"type":["string","number"],"maxLength":256},"key":{"type":"string","enum":["ArrowLeft","ArrowRight","ArrowUp","ArrowDown","Enter","Space","Home","End","Tab","Escape"]},"ms":{"type":"integer","minimum":0,"maximum":6000}
                    },"required":["action"],"additionalProperties":false}}}),
                &[],
            ));
        }
        if self.browser.is_some() {
            let mut properties = json!({
                "action":{"enum":["open","observe","click","select","scroll"],"type":"string"},
                "target":{"enum":["builtin","edge","chrome"],"type":"string","description":"主会话可选。指定时为本次会话打开对应浏览器"},
                "url":{"type":"string"},"position":{"type":"integer"},"element":{"type":"integer"},
                "observation":{"type":"string"},"value":{"type":"string"},"down":{"type":"boolean"}
            });
            if !self.shared_page {
                properties.as_object_mut().unwrap().remove("target");
            }
            tools.push(tool("browser_page","查看网页或操作已授权页面。独立采集页只允许同源 GET/HEAD，本地表单和写入联调用 project_preview 的 localPort。先 open + url，再 observe，后者只需 action，可选数字 position。点击或滚动需最新 observation。",properties,&["action"]));
        }
        if self.desktop.is_some() {
            let mut actions = vec!["observe", "scroll"];
            if self.desktop_images {
                actions.push("capture");
            }
            if self.desktop_writable {
                actions.extend(["invoke", "setText"]);
                if self.desktop_images {
                    actions.push("clickAt");
                }
            }
            tools.push(tool(
                "desktop_window",
                "读取已授权窗口，操作控件使用最近的 observation",
                json!({
                    "action":{"type":"string","enum":actions},"observation":{"type":"string"},
                    "x":{"type":"integer"},"y":{"type":"integer"},"element":{"type":"integer"},
                    "value":{"type":"string"},"down":{"type":"boolean"}
                }),
                &["action"],
            ));
        }
        tools.extend(self.services.iter().enumerate().map(|(i,g)|json!({
            "name":format!("mcp_{i}"),
            "description":format!("{} · {}。{}",g.service_name,g.tool.name,g.tool.description.as_deref().unwrap_or("")),
            "inputSchema":g.tool.input_schema
        })));
        tools
    }

    fn resolve(&self, handle: &str) -> Option<&ServiceTool> {
        handle
            .strip_prefix("mcp_")
            .and_then(|v| v.parse::<usize>().ok())
            .and_then(|index| self.services.get(index))
    }

    pub(super) async fn call(
        &self,
        service: &ChatService,
        run: &ChatRun,
        cancel: &AtomicBool,
        name: &str,
        args: Map<String, Value>,
        working_copy: Option<&std::path::Path>,
    ) -> Result<ToolReply, AppError> {
        if cancel.load(Ordering::Acquire) {
            return Err(stopped());
        }
        if name == "desktop_window" {
            let desktop = self.desktop.as_ref().ok_or_else(|| {
                AppError::new("desktop_control", "请先在当前会话选择并交还窗口。")
            })?;
            let action: DesktopAction =
                serde_json::from_value(Value::Object(args)).map_err(|_| {
                    AppError::new("desktop_control", "窗口操作参数无效，请重新观察窗口。")
                })?;
            if action.requires_full_permission() && !self.desktop_writable {
                return Err(AppError::new(
                    "desktop_permission",
                    "操作此窗口需要完全访问权限。",
                ));
            }
            if matches!(
                action,
                DesktopAction::Capture | DesktopAction::ClickAt { .. }
            ) && !self.desktop_images
            {
                return Err(AppError::new(
                    "desktop_image",
                    "读取窗口画面需要支持图片的模型和可用的图片名额。",
                ));
            }
            let label = action.label();
            let reply = desktop
                .host
                .act(
                    desktop.session.clone(),
                    desktop.lease.clone(),
                    run.clone(),
                    action,
                )
                .await?;
            let frame = reply
                .image
                .map(|image| {
                    let observation = reply.data["observation"]
                        .as_str()
                        .ok_or_else(|| AppError::new("desktop_image", "窗口画面缺少观察编号。"))?;
                    Ok::<_, AppError>((Some(observation.to_owned()), image))
                })
                .transpose()?;
            service.with_store(|s| s.record_tool_step(&run.id, &format!("桌面窗口 · {label}")))?;
            return Ok(ToolReply {
                text: reply.data.to_string(),
                frame,
            });
        }
        let text = match name {
            "project_preview" => {
                let (host, root) = service
                    .browser
                    .as_ref()
                    .zip(self.preview_root.as_deref())
                    .ok_or_else(|| {
                        AppError::new("browser_control", "请在可写的项目根目录渲染页面。")
                    })?;
                let mut preview = preview_request(&args)?;
                preview.image &= self.desktop_images;
                service.with_store(|s| s.require_agent_network())?;
                let root = if preview.save {
                    root
                } else {
                    working_copy.unwrap_or(root)
                };
                let result = host.preview_project(root, &preview).await?;
                let mut receipt = serde_json::from_str::<Value>(&result)
                    .map_err(|_| AppError::new("browser_control", "预览回执格式无效。"))?;
                // 预览拼图只随下一次视觉请求传给模型，不把编码后的图像放进文本历史。
                let contact = receipt
                    .as_object_mut()
                    .and_then(|obj| obj.remove("contactSheet"))
                    .unwrap_or_default();
                let frame = contact
                    .as_str()
                    .filter(|_| preview.image)
                    .and_then(|s| STANDARD.decode(s).ok())
                    .map(|bytes| {
                        (
                            None,
                            ChatImageData {
                                mime: "image/jpeg".into(),
                                bytes,
                            },
                        )
                    });
                receipt["imageAttached"] = json!(frame.is_some());
                if preview.local_port.is_some() {
                    if let Some(check) = ProjectCheck::from_receipt(run, &preview, &receipt)
                        && let Ok(mut jobs) = service.jobs.lock()
                        && let Some(job) = jobs.get_mut(&run.id)
                    {
                        job.project_check = Some(check);
                    }
                    service.recent_checks(run, &mut receipt);
                }
                if preview.save {
                    let file = receipt["screenshot"].as_str().unwrap_or_default();
                    service.with_store(|s| s.record_project_preview(&run.id, file))?;
                    (service.workspace_changed)(run.root_session());
                }
                return Ok(ToolReply {
                    text: receipt.to_string(),
                    frame,
                });
            }
            "browser_page" => {
                service.with_store(|s| s.require_agent_network())?;
                let page = self.browser.as_ref().ok_or_else(|| {
                    AppError::new("browser_control", "当前无法使用 Agent 浏览器。")
                })?;
                let action: hanaloom_core::browser::PageAction =
                    serde_json::from_value(Value::Object(args)).map_err(|_| {
                        AppError::new(
                            "browser_action",
                            "网页动作未执行。open 需要 url。observe 可传数字 position。click 需要 observation 和数字 element。select 另需字符串 value。scroll 需要 observation 和布尔值 down。",
                        )
                    })?;
                let label = action.label();
                let returned = page
                    .host
                    .act(&page.session, &page.lease, run, action)
                    .await?;
                let step = if page.lease.0.lock().is_ok_and(|id| id.is_none()) {
                    let receipt = serde_json::from_str::<Value>(&returned).unwrap_or_default();
                    match receipt["control"]
                        .as_str()
                        .or_else(|| receipt["url"].as_str())
                    {
                        Some(detail) if !detail.is_empty() => {
                            format!("采集网页 · {label} · {detail}")
                        }
                        _ => format!("采集网页 · {label}"),
                    }
                } else {
                    format!("会话浏览器 · {label}")
                };
                service.with_store(|s| s.record_tool_step(&run.id, &step))?;
                Ok(returned)
            }
            "web_search" => {
                let q = hanaloom_core::search_query(
                    args.get("query").and_then(Value::as_str).unwrap_or(""),
                )?;
                let connection = service.with_store(|s| {
                    s.require_agent_network()?;
                    Ok(s.snapshot()?.automatic_search())
                })?;
                service.with_store(|s| s.record_tool_step(&run.id, "正在联网搜索"))?;
                let _slot = service.search_queue.acquire(connection.provider).await?;
                if cancel.load(Ordering::Acquire) {
                    return Err(stopped());
                }
                service.with_store(|s| s.require_agent_network())?;
                let result =
                    research::search(&connection, q, &uuid::Uuid::new_v4().to_string()).await?;
                let evidence = SearchEvidence {
                    queries: Vec::new(),
                    provider: connection.provider,
                    partial: result.partial,
                    fetched_at: research::now(),
                    sources: result.sources,
                };
                service.with_store(|s| {
                    s.record_agent_search(&run.id, &connection, q, &evidence)?;
                    s.record_tool_step(
                        &run.id,
                        &format!("网页搜索已返回 · {} 个来源", evidence.sources.len()),
                    )
                })?;
                Ok(evidence.context(q))
            }
            "web_read" => {
                service.with_store(|s| s.require_agent_network())?;
                let url = args.get("url").and_then(Value::as_str).unwrap_or_default();
                let page = research::fetch_page(url).await?;
                service.with_store(|s| {
                    s.record_tool_step(&run.id, &format!("网页已读取 · {}", page.final_url))
                })?;
                serde_json::to_string(&page)
                    .map_err(|_| AppError::new("web_page", "无法读取网页结果。"))
            }
            _ => {
                let selected = self
                    .resolve(name)
                    .ok_or_else(|| {
                        AppError::new(
                            "tool_unknown",
                            "宿主未提供此工具，本次没有执行。文件与命令请使用 Agent CLI 原生工具；MCP 工具请先按目录确认名称。",
                        )
                    })?;
                let ensure_enabled = || {
                    service.with_store(|s| {
                        if s.enabled_mcp_extensions()?
                            .iter()
                            .any(|entry| entry.id == selected.server)
                        {
                            Ok(())
                        } else {
                            Err(AppError::new("mcp_disabled", "该 MCP 服务已停用或移除。"))
                        }
                    })
                };
                ensure_enabled()?;
                let config = mcp::stored(&selected.server)?;
                service.with_store(|s| {
                    s.record_tool_step(&run.id, &format!("调用 MCP · {}", selected.tool.name))
                })?;
                let invoke = mcp::invoke(&config, &selected.tool, args);
                tokio::pin!(invoke);
                let result = loop {
                    tokio::select! {
                        result=&mut invoke=>break result?,
                        _=tokio::time::sleep(std::time::Duration::from_secs(1))=>{ensure_enabled()?;}
                    }
                };
                ensure_enabled()?;
                let outcome = if result.is_error == Some(true) {
                    "报告错误"
                } else {
                    "已返回"
                };
                service.with_store(|s| {
                    s.record_tool_step(&run.id, &format!("MCP {outcome} · {}", selected.tool.name))
                })?;
                let text = serde_json::to_string(&result)
                    .map_err(|_| AppError::new("mcp_result", "无法读取工具结果。"))?;
                if result.is_error == Some(true) {
                    return Err(AppError::new("mcp_tool_error", &text));
                }
                Ok(text)
            }
        }?;
        Ok(ToolReply { text, frame: None })
    }

    pub(super) fn validate_desktop_frame(
        &self,
        run: &ChatRun,
        observation: &str,
    ) -> Result<(), AppError> {
        let desktop = self
            .desktop
            .as_ref()
            .ok_or_else(|| AppError::new("desktop_control", "桌面操控已结束。"))?;
        desktop
            .host
            .validate_frame(&desktop.session, &desktop.lease, run, observation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(args: Value) -> Result<ProjectPreview, AppError> {
        preview_request(args.as_object().unwrap())
    }

    #[test]
    fn check_sharing_is_recent_scoped_and_excludes_page_content() {
        let run: ChatRun = serde_json::from_value(json!({
            "id":"a","sessionId":"a","projectId":"p","runtimeVersion":"1",
            "member":{"id":"a","name":"甲","runtime":"codex","prompt":"",
                "reasoning":"officialDefault","permission":"workspace"},
            "status":"running","message":""
        }))
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let store = hanaloom_core::Store::open(&tmp.path().join("test.db")).unwrap();
        let service = ChatService::new(
            std::sync::Arc::new(std::sync::Mutex::new(Ok(store))),
            Default::default(),
        );
        let preview = request(json!({"localPort":8765,"width":390})).unwrap();
        let receipt = json!({"network":[{"method":"GET","status":200},
            {"method":"POST","status":201,"body":"private"},
            {"method":"POST","status":201},{"method":"POST","status":409}],
            "title":"private","contactSheet":"private"});
        assert!(ProjectCheck::from_receipt(&run, &preview, &json!({"network":[]})).is_none());
        for id in ["self", "another", "expired", "other-project", "other-task"] {
            let mut worker = super::super::ActiveChat::new(&run, Default::default());
            let mut check = ProjectCheck::from_receipt(&run, &preview, &receipt).unwrap();
            match id {
                "expired" => check.at -= std::time::Duration::from_secs(181),
                "other-project" => check.project = "p2".into(),
                "other-task" => worker.root = "b".into(),
                _ => {}
            }
            worker.project_check = Some(check);
            let key = if id == "self" { &run.id } else { id };
            service.jobs.lock().unwrap().insert(key.to_string(), worker);
        }
        let mut data = json!({});
        service.recent_checks(&run, &mut data);
        assert_eq!(data["recentChecks"].as_array().unwrap().len(), 1);
        assert_eq!(
            data["recentChecks"][0]["responses"],
            json!(["POST 201", "POST 409"])
        );
        assert!(!data.to_string().contains("private"));
    }

    #[test]
    fn preview_accepts_unambiguous_slider_and_wait_values_without_saving() {
        let steps = json!([
            {"action":"fill","selector":"#level","value":-2.5,"key":null},
            {"action":"wait","ms":"50"},
            {"action":"press","selector":"#level","key":"ArrowRight"}
        ]);
        for sequence in [steps.clone(), json!(steps.to_string())] {
            let result = request(json!({"width":"390","height":844,"steps":sequence})).unwrap();
            assert_eq!((result.width, result.height), (390, 844));
            assert!(!result.save);
            assert!(result.image);
            assert!(matches!(&result.steps[0], PreviewStep::Fill {value,..} if value == "-2.5"));
            assert!(matches!(result.steps[1], PreviewStep::Wait { ms: 50 }));
        }
        assert!(request(json!({"deliverPng":true})).unwrap().save);
        assert!(!request(json!({"image":false})).unwrap().image);
    }

    #[test]
    fn preview_reports_the_exact_bad_step_before_any_browser_action() {
        for (step, field) in [
            (json!({"action":"click"}), "selector"),
            (json!({"action":"fill","selector":"#level"}), "value"),
            (
                json!({"action":"press","selector":"#level","key":"Unknown"}),
                "key",
            ),
            (json!({"action":"wait","ms":"6000"}), "6000"),
            (json!({"action":"evaluate","value":"do not echo"}), "action"),
        ] {
            let error = request(json!({"steps":[{"action":"wait","ms":1},step]}))
                .err()
                .unwrap();
            assert!(error.message.contains("第 2 步") && error.message.contains(field));
            assert!(!error.message.contains("do not echo"));
        }
        assert!(request(json!({"width":"10000"})).is_err());
        assert!(request(json!({"entry":"../index.htm"})).is_err());
        assert!(request(json!({"entry":"./start.htm?q=1"})).is_ok());
    }

    #[test]
    fn live_preview_uses_an_explicit_local_port_and_an_existing_project_path() {
        assert_eq!(request(json!({})).unwrap().local_port, None);
        for (port, want) in [
            (json!(1024), 1024),
            (json!("8765"), 8765),
            (json!(65535), 65535),
        ] {
            let preview = request(json!({"localPort":port,"entry":"web/index.html?q=1"})).unwrap();
            assert_eq!(preview.local_port, Some(want));
            assert!(!preview.save);
        }
        for port in [
            json!(80),
            json!(0),
            json!(65536),
            json!(1234.5),
            json!(true),
            json!("http://localhost:8765"),
            json!("8765/path"),
        ] {
            assert!(request(json!({"localPort":port})).is_err());
        }
        for path in [
            "http://127.0.0.1:8765/index.html",
            "//evil.test/a.html",
            "../a.html",
            ".private/a.html",
        ] {
            assert!(request(json!({"entry":path,"localPort":8765})).is_err());
        }
    }

    #[test]
    fn native_dialog_confirmation_is_opt_in_for_an_individual_action() {
        let preview = request(json!({"steps":[
            {"action":"click","selector":"#one"},
            {"action":"press","key":"Enter","selector":"#two","confirm":true}
        ]}))
        .unwrap();
        assert!(matches!(
            preview.steps[0],
            PreviewStep::Click { confirm: false, .. }
        ));
        assert!(matches!(
            preview.steps[1],
            PreviewStep::Press { confirm: true, .. }
        ));
        assert!(request(json!({"steps":[{"action":"wait","ms":100,"confirm":true}]})).is_err());
        assert!(
            request(json!({"steps":[{"action":"click","selector":"#one","confirm":"true"}]}))
                .is_err()
        );
    }
}
