use hanaloom_core::{AppError, ExtensionTool};
use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, Tool},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, TokioChildProcess,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashSet},
    process::Stdio,
    time::Duration,
};

#[derive(Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "camelCase", deny_unknown_fields)]
pub enum Connection {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        bearer: Option<String>,
    },
}

fn failure() -> AppError {
    AppError::new(
        "mcp_connection",
        "连接失败，请核对服务地址、凭据或启动参数。",
    )
}
fn timeout_error() -> AppError {
    AppError::new("mcp_timeout", "MCP 服务未在时限内响应。")
}

pub fn stored(id: &str) -> Result<Connection, AppError> {
    if !id.starts_with("mcp:") {
        return Err(failure());
    }
    serde_json::from_str(&crate::vault::get(id)?).map_err(|_| failure())
}

impl Connection {
    pub fn validate(&self) -> Result<(), AppError> {
        match self {
            Self::Http { url, bearer } => {
                let u = reqwest::Url::parse(url).map_err(|_| failure())?;
                let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
                if !(u.scheme() == "https" || local && u.scheme() == "http")
                    || u.host_str().is_none()
                    || !u.username().is_empty()
                    || u.password().is_some()
                    || u.fragment().is_some()
                    || bearer.as_ref().is_some_and(|b| b.contains(['\n', '\r']))
                {
                    return Err(AppError::new(
                        "mcp_url",
                        "请输入 HTTPS 地址。本机服务也可使用 HTTP。",
                    ));
                }
            }
            Self::Stdio { command, args, env } => {
                if command.trim().is_empty()
                    || command.contains(['\n', '\r', '\0'])
                    || args.len() > 64
                    || args.iter().any(|s| s.contains('\0'))
                    || env.keys().any(|k| {
                        k.is_empty() || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    })
                    || env.values().any(|v| v.contains('\0'))
                {
                    return Err(AppError::new(
                        "mcp_command",
                        "请核对可执行程序、逐行参数和环境变量。",
                    ));
                }
            }
        }
        Ok(())
    }
    async fn connect(&self) -> Result<RunningService<RoleClient, ()>, AppError> {
        self.validate()?;
        let result = match self {
            Self::Stdio { command, args, env } => {
                let mut cmd = tokio::process::Command::new(command);
                cmd.args(args).env_clear();
                for name in [
                    "PATH",
                    "SystemRoot",
                    "WINDIR",
                    "PATHEXT",
                    "TEMP",
                    "TMP",
                    "HOME",
                    "USERPROFILE",
                    "APPDATA",
                    "LOCALAPPDATA",
                    "ProgramFiles",
                    "COMSPEC",
                    "LANG",
                ] {
                    if let Some(v) = std::env::var_os(name) {
                        cmd.env(name, v);
                    }
                }
                cmd.envs(env).kill_on_drop(true);
                #[cfg(windows)]
                cmd.creation_flags(0x08000000);
                let (transport, _) = TokioChildProcess::builder(cmd)
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|_| failure())?;
                ().serve(transport).await
            }
            Self::Http { url, bearer } => {
                let mut config = StreamableHttpClientTransportConfig::with_uri(url.as_str());
                config.auth_header = bearer.clone();
                config.allow_stateless = true;
                config.max_json_response_size = 512 * 1024;
                config.max_sse_event_size = 512 * 1024;
                let client = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .map_err(|_| failure())?;
                ().serve(StreamableHttpClientTransport::with_client(client, config))
                    .await
            }
        };
        result.map_err(|_| failure())
    }
}

pub async fn discover(config: &Connection) -> Result<(String, Vec<Tool>), AppError> {
    tokio::time::timeout(Duration::from_secs(20), async {
        let client = config.connect().await?;
        let version = client
            .peer_info()
            .and_then(|info| info.server_info.clone())
            .map(|info| info.version)
            .unwrap_or_default();
        let tools = client.list_all_tools().await.map_err(|_| failure())?;
        let mut names = HashSet::new();
        if tools.len() > 256
            || tools
                .iter()
                .any(|t| t.name.is_empty() || !names.insert(t.name.as_ref()))
        {
            return Err(AppError::new(
                "mcp_tools",
                "服务工具目录过大或包含重复工具名。",
            ));
        }
        client.cancel().await.map_err(|_| failure())?;
        Ok((version, tools))
    })
    .await
    .map_err(|_| timeout_error())?
}

pub fn info(t: &Tool) -> ExtensionTool {
    ExtensionTool {
        name: t.name.to_string(),
        description: t
            .description
            .as_deref()
            .unwrap_or("")
            .chars()
            .take(400)
            .collect(),
        read_only: t.annotations.as_ref().and_then(|a| a.read_only_hint) == Some(true),
    }
}

pub async fn invoke(
    config: &Connection,
    tool: &Tool,
    arguments: Map<String, Value>,
) -> Result<CallToolResult, AppError> {
    tokio::time::timeout(Duration::from_secs(50), async {
        let client = config.connect().await?;
        // 服务可在两次连接间升级。调用前重新校验工具契约和原授权的只读属性。
        let tools = client.list_all_tools().await.map_err(|_| failure())?;
        if !tools.iter().any(|t| {
            t.name == tool.name
                && t.input_schema == tool.input_schema
                && info(t).read_only == info(tool).read_only
        }) {
            return Err(AppError::new(
                "mcp_changed",
                "工具定义已变化，请重新检测服务。",
            ));
        }
        let result = client
            .call_tool(CallToolRequestParams::new(tool.name.to_string()).with_arguments(arguments))
            .await
            .map_err(|_| AppError::new("mcp_call", "服务未完成本次工具调用。"))?;
        let _ = client.cancel().await;
        Ok(result)
    })
    .await
    .map_err(|_| timeout_error())?
}
