use hanaloom_core::AppError;
use serde_json::{Value, json};
use std::collections::HashSet;

struct Tool {
    alias: String,
    name: String,
    namespace: Option<String>,
    custom: bool,
    definition: Value,
}
pub(super) struct Tools(Vec<Tool>);
fn wire_name(label: &str) -> String {
    label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect()
}

impl Tools {
    pub fn parse(input: &Value) -> Result<Self, AppError> {
        let mut tools = Vec::new();
        let mut names = HashSet::new();
        let mut identities = HashSet::new();
        // 优先为顶层原名留位，分组和替换字符产生的别名不能占用它。
        // 新版 CLI 也会按输入项发送本次目录。两个来源共用重名、命名空间和返回值检查。
        let mut definitions = input["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        for item in input["input"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["type"] == "additional_tools")
        {
            let extra = item["tools"]
                .as_array()
                .ok_or_else(|| AppError::new("route_tool", "工具分组格式无效。"))?;
            definitions.extend(extra);
        }
        let reserved: HashSet<_> = definitions
            .iter()
            .filter(|d| d["type"] != "namespace")
            .filter_map(|d| d["name"].as_str())
            .filter(|name| wire_name(name) == *name)
            .collect();
        let mut add = |definition: &Value, namespace: Option<&str>| -> Result<(), AppError> {
            let kind = definition["type"].as_str().unwrap_or("");
            if !matches!(kind, "function" | "custom") {
                let kind: String = kind
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .take(40)
                    .collect();
                return Err(AppError::new(
                    "route_tool",
                    &format!("兼容路由尚不支持工具类型 {kind}。"),
                ));
            }
            let name = definition["name"]
                .as_str()
                .ok_or_else(|| AppError::new("route_tool", "工具定义缺少名称。"))?;
            if name.trim().is_empty()
                || !identities.insert((namespace.map(str::to_owned), name.to_owned()))
            {
                return Err(AppError::new(
                    "route_tool",
                    "工具名称为空或在同一分组中重复。",
                ));
            }
            // 模型会看到 CLI 的工具说明和提示词。尽量保留原名，避免同一工具在正文和协议中有两套无关的名字。
            let label = namespace.map_or_else(|| name.to_owned(), |n| format!("{n}__{name}"));
            let base = wire_name(&label);
            let mut alias = base.clone();
            let mut suffix = 1;
            while (reserved.contains(alias.as_str()) && (namespace.is_some() || alias != name))
                || !names.insert(alias.clone())
            {
                let tail = format!("_{suffix}");
                alias = format!("{}{}", &base[..base.len().min(64 - tail.len())], tail);
                suffix += 1;
            }
            let custom = kind == "custom";
            let mut description = format!(
                "{}{}",
                definition["description"].as_str().unwrap_or(""),
                if custom {
                    format!(
                        "\nPass the exact tool text as input. Format specification: {}",
                        definition["format"]
                    )
                } else {
                    String::new()
                }
            );
            let mut parameters = if custom {
                json!({"type":"object","properties":{"input":{"type":"string"}},"required":["input"],"additionalProperties":false})
            } else {
                definition["parameters"].clone()
            };
            // Windows 的 bash.exe 可能只是系统启动别名。终端由本地适配层指定，
            // 不把可选 shell 暴露给兼容模型，也不改写命令正文或第三方同名工具。
            if cfg!(windows) && namespace.is_none() && name == "exec_command" && !custom {
                description = "cmd 字段直接填写 Windows PowerShell 命令，无需指定或嵌套解释器。读中文用 Get-Content -Encoding utf8，改文件用 apply_patch。仅输出必要的几行，按需设置 max_output_tokens。".into();
                if let Some(properties) = parameters
                    .get_mut("properties")
                    .and_then(Value::as_object_mut)
                {
                    properties.remove("shell");
                }
                if let Some(required) = parameters.get_mut("required").and_then(Value::as_array_mut)
                {
                    required.retain(|key| key != "shell");
                }
            }
            tools.push(Tool{alias:alias.clone(),name:name.into(),namespace:namespace.map(str::to_owned),custom,definition:json!({"type":"function","function":{"name":alias,"description":description,"parameters":parameters}})});
            Ok(())
        };
        for definition in definitions {
            if definition["type"] == "namespace" {
                let namespace = definition["name"]
                    .as_str()
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| AppError::new("route_tool", "工具分组缺少名称。"))?;
                for tool in definition["tools"]
                    .as_array()
                    .ok_or_else(|| AppError::new("route_tool", "工具分组格式无效。"))?
                {
                    add(tool, Some(namespace))?;
                }
            } else {
                add(definition, None)?;
            }
        }
        Ok(Self(tools))
    }
    pub fn definitions(&self) -> Vec<Value> {
        self.0.iter().map(|t| t.definition.clone()).collect()
    }
    pub fn name(&self, item: &Value) -> Result<String, AppError> {
        self.0
            .iter()
            .find(|t| {
                Some(t.name.as_str()) == item["name"].as_str()
                    && t.namespace.as_deref() == item["namespace"].as_str()
            })
            .map(|t| t.alias.clone())
            .ok_or_else(|| AppError::new("route_tool", "历史工具调用未找到对应定义。"))
    }
    fn resolve(&self, name: &str) -> Result<&Tool, AppError> {
        // 发送给模型的协议名全局唯一。只有原样未命中时才考虑 CLI 给出的原生名。
        if let Some(tool) = self.0.iter().find(|t| t.alias == name) {
            return Ok(tool);
        }
        let mut candidates = self.0.iter().filter(|t| {
            t.name == name
                || t.namespace
                    .as_ref()
                    .is_some_and(|n| name == format!("{n}.{}", t.name))
        });
        let spec = candidates.next().ok_or_else(|| {
            AppError::new("route_tool", "模型请求了本轮目录之外的工具，未执行该调用。")
        })?;
        if candidates.next().is_some() {
            return Err(AppError::new(
                "route_tool",
                "多个工具使用相同名称，无法确定分组，未执行该调用。",
            ));
        }
        Ok(spec)
    }
    pub fn restore(&self, output: &mut Value) -> Result<(), AppError> {
        for item in output["output"].as_array_mut().into_iter().flatten() {
            if item["type"] != "function_call" {
                continue;
            }
            let spec = self.resolve(item["name"].as_str().unwrap_or_default())?;
            item["name"] = json!(spec.name);
            if let Some(namespace) = &spec.namespace {
                item["namespace"] = json!(namespace);
            }
            if cfg!(windows)
                && spec.namespace.is_none()
                && spec.name == "exec_command"
                && !spec.custom
            {
                let mut args: serde_json::Map<String, Value> = serde_json::from_str(
                    item["arguments"].as_str().unwrap_or_default(),
                )
                .map_err(|_| AppError::new("route_tool", "PowerShell 命令参数格式无效。"))?;
                args.insert("shell".into(), json!("powershell.exe"));
                item["arguments"] = json!(Value::Object(args).to_string());
            }
            if spec.custom {
                let args: Value = serde_json::from_str(item["arguments"].as_str().unwrap_or(""))
                    .map_err(|_| AppError::new("route_tool", "自定义工具参数格式无效。"))?;
                item["input"] = json!(
                    args["input"]
                        .as_str()
                        .ok_or_else(|| AppError::new("route_tool", "自定义工具缺少文本参数。"))?
                );
                item["type"] = json!("custom_tool_call");
                if let Some(object) = item.as_object_mut() {
                    object.remove("arguments");
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn powershell_is_pinned_only_for_the_native_terminal() {
        let def = json!({"name":"exec_command","type":"function","description":"Bash",
            "parameters":{"type":"object","required":["cmd"],"properties":{"cmd":{"type":"string"},"shell":{"type":"string"}}}});
        let tools = Tools::parse(
            &json!({"tools":[def,{"type":"namespace","name":"external","tools":[def]}]}),
        )
        .unwrap();
        let defs = tools.definitions();
        assert!(
            defs[0]["function"]["parameters"]["properties"]
                .get("shell")
                .is_none()
        );
        assert!(
            defs[1]["function"]["parameters"]["properties"]
                .get("shell")
                .is_some()
        );
        for shell in [Value::Null, json!("bash"), json!("/bin/sh"), json!("")] {
            let args = json!({"cmd":"Get-ChildItem -Force","shell":shell,"max_output_tokens":113});
            let mut reply = json!({"output":[{"name":"exec_command","type":"function_call","arguments":args.to_string()},
                {"name":"external__exec_command","type":"function_call","arguments":args.to_string()}]});
            tools.restore(&mut reply).unwrap();
            let native: Value =
                serde_json::from_str(reply["output"][0]["arguments"].as_str().unwrap()).unwrap();
            assert_eq!(
                native,
                json!({"cmd":"Get-ChildItem -Force","shell":"powershell.exe","max_output_tokens":113})
            );
            assert_eq!(reply["output"][1]["arguments"], args.to_string());
        }
    }
    #[test]
    fn namespaces_with_identical_tool_names_do_not_collide() {
        let request = json!({"tools":[{"type":"namespace","name":"first","tools":[{"type":"function","name":"read","parameters":{"type":"object"}}]},{"type":"namespace","name":"second","tools":[{"type":"custom","name":"read","format":{"type":"text"}}]}]});
        let tools = Tools::parse(&request).unwrap();
        assert_ne!(
            tools
                .name(&json!({"name":"read","namespace":"first"}))
                .unwrap(),
            tools
                .name(&json!({"name":"read","namespace":"second"}))
                .unwrap()
        );
        let mut output = json!({"output":[{"type":"function_call","name":"second__read","arguments":"{\"input\":\"raw tool input\"}","call_id":"call-1"}]});
        tools.restore(&mut output).unwrap();
        assert_eq!(output["output"][0]["type"], "custom_tool_call");
        assert_eq!(output["output"][0]["input"], "raw tool input");
        assert_eq!(output["output"][0]["namespace"], "second");
        assert_eq!(output["output"][0]["call_id"], "call-1");
        for name in ["read", "not_registered"] {
            let mut invalid = json!({"output":[{"type":"function_call","name":name,"arguments":"{}","call_id":"call-2"}]});
            assert!(tools.restore(&mut invalid).is_err());
        }
    }

    #[test]
    fn native_names_round_trip_and_wire_aliases_remain_distinct() {
        let prefix = "a".repeat(70);
        let request = json!({"tools":[{"type":"function","name":"exec_command"},
            {"type":"namespace","name":"mcp__hanaloom","tools":[{"type":"function","name":"agent_start"}]},
            {"type":"function","name":format!("{prefix}1")},{"type":"function","name":format!("{prefix}2")}]});
        let tools = Tools::parse(&request).unwrap();
        let defs = tools.definitions();
        assert_eq!(defs[0]["function"]["name"], "exec_command");
        assert_eq!(defs[1]["function"]["name"], "mcp__hanaloom__agent_start");
        assert_ne!(defs[2]["function"]["name"], defs[3]["function"]["name"]);
        assert!(
            defs.iter()
                .all(|d| d["function"]["name"].as_str().unwrap().len() <= 64)
        );
        for name in [
            "mcp__hanaloom__agent_start",
            "mcp__hanaloom.agent_start",
            "agent_start",
        ] {
            let mut call = json!({"output":[{"type":"function_call","name":name,"arguments":"{}","call_id":"x"}]});
            tools.restore(&mut call).unwrap();
            assert_eq!(call["output"][0]["namespace"], "mcp__hanaloom");
            assert_eq!(call["output"][0]["name"], "agent_start");
        }
    }

    #[test]
    fn exact_wire_names_win_over_short_names_and_generated_aliases() {
        let tools = Tools::parse(&json!({"tools":[
            {"type":"namespace","name":"a","tools":[{"type":"function","name":"read"}]},
            {"type":"function","name":"read"},
            {"type":"function","name":"a__read"},
            {"type":"function","name":"a__read_1"}
        ]}))
        .unwrap();
        assert_eq!(tools.resolve("read").unwrap().namespace, None);
        assert_eq!(tools.resolve("a__read").unwrap().namespace, None);
        assert_eq!(
            tools.resolve("a__read_2").unwrap().namespace.as_deref(),
            Some("a")
        );
        assert_eq!(tools.resolve("a.read").unwrap().name, "read");
        assert!(tools.resolve("Read").is_err());
        assert!(tools.resolve("read ").is_err());
        assert!(Tools::parse(&json!({"tools":[{"type":"function","name":"read"},{"type":"function","name":"read"}]})).is_err());
    }
}
