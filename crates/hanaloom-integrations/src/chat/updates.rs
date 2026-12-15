//! 每个进程一份待收序号。用户原话只交给已选定的收件人，不从模型传来的游标推测已读。
use hanaloom_core::ApiProtocol;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct Inbox {
    pending: BTreeMap<u32, Arc<str>>,
    // CLI 自行重建请求历史。按原工具回执定位，防止下一次请求丢失或反复追加同一句。
    history: BTreeMap<u32, (String, Arc<str>)>,
}

impl Inbox {
    fn received(&mut self, id: u32) {
        self.pending.remove(&id);
        self.history.remove(&id);
    }
}

#[derive(Clone, Default)]
pub(crate) struct UserUpdates(Arc<Mutex<Inbox>>);

impl UserUpdates {
    pub fn push(&self, sequence: u32, text: Arc<str>) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .insert(sequence, text);
    }

    pub fn latest(&self) -> Option<(u32, Arc<str>)> {
        let inbox = self.0.lock().unwrap_or_else(|e| e.into_inner());
        inbox
            .pending
            .last_key_value()
            .map(|(&id, text)| (id, text.clone()))
    }

    /// 只有工具实际交回的用户消息才能消除待收项，普通队友消息和客户端指定的 after 均无效。
    pub fn acknowledge(&self, result: &Value) {
        let mut inbox = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if inbox.pending.is_empty() && inbox.history.is_empty() {
            return;
        }
        for key in ["messages", "discussion"] {
            if let Some(posts) = result[key].as_array() {
                for post in posts
                    .iter()
                    .filter(|p| p["plan"] == "feedback" && p["runId"] == "")
                {
                    if let Some(id) = post["sequence"]
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                    {
                        inbox.received(id);
                    }
                }
            }
        }
        let plan = &result["plan"];
        if let (Some(id), Some(text)) = (
            plan["id"].as_u64().and_then(|v| u32::try_from(v).ok()),
            plan["feedback"].as_str(),
        ) && inbox
            .pending
            .get(&id)
            .or_else(|| inbox.history.get(&id).map(|(_, value)| value))
            .is_some_and(|value| value.as_ref() == text)
        {
            inbox.received(id);
        }
    }

    pub fn acknowledge_plan(&self, plan: &hanaloom_core::TeamPlan) {
        let mut inbox = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for sequence in plan.feedback_sequences() {
            inbox.received(sequence);
        }
    }

    /// 只在完整工具调用的回执之后插入真实用户消息。后台请求和没有可辨识回执的 CLI
    /// 保留待收状态，由现有工具或进程结束时的接续处理。
    pub fn attach(&self, protocol: &ApiProtocol, input: &mut Value) {
        let mut inbox = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if inbox.pending.is_empty() && inbox.history.is_empty() {
            return;
        }
        let field = match protocol {
            ApiProtocol::OpenAiResponses => "input",
            ApiProtocol::Gemini => "contents",
            _ => "messages",
        };
        let Some(messages) = input.get_mut(field).and_then(Value::as_array_mut) else {
            return;
        };
        if let Some(anchor) = messages
            .iter()
            .rev()
            .find(|m| m["type"] != "additional_tools")
            .and_then(|m| tool_id(protocol, m))
            .map(str::to_owned)
        {
            for (sequence, text) in std::mem::take(&mut inbox.pending) {
                inbox.history.insert(sequence, (anchor.clone(), text));
            }
        }
        for (id, text) in inbox.history.values().rev() {
            let Some(pos) = messages
                .iter()
                .rposition(|m| tool_id(protocol, m) == Some(id))
            else {
                continue;
            };
            match protocol {
                ApiProtocol::Anthropic => {
                    if let Some(content) = messages[pos]["content"].as_array_mut() {
                        let index = content
                            .iter()
                            .rposition(|v| v["type"] == "tool_result")
                            .map_or(0, |i| i + 1);
                        content.insert(index, json!({"type":"text","text":text.as_ref()}));
                    }
                }
                ApiProtocol::Gemini => {
                    if let Some(parts) = messages[pos]["parts"].as_array_mut() {
                        let index = parts
                            .iter()
                            .rposition(|v| v.get("functionResponse").is_some())
                            .map_or(0, |i| i + 1);
                        parts.insert(index, json!({"text":text.as_ref()}));
                    }
                }
                _ => messages.insert(pos + 1, json!({"role":"user","content":text.as_ref()})),
            }
        }
    }
}

fn tool_id<'a>(protocol: &ApiProtocol, m: &'a Value) -> Option<&'a str> {
    match protocol {
        ApiProtocol::OpenAiChat if m["role"] == "tool" => m["tool_call_id"].as_str(),
        ApiProtocol::OpenAiResponses
            if matches!(
                m["type"].as_str(),
                Some("function_call_output" | "custom_tool_call_output")
            ) =>
        {
            m["call_id"].as_str()
        }
        ApiProtocol::Anthropic if m["role"] == "user" => m["content"]
            .as_array()?
            .iter()
            .rev()
            .find(|v| v["type"] == "tool_result")?["tool_use_id"]
            .as_str(),
        ApiProtocol::Gemini if m["role"] != "model" => m["parts"]
            .as_array()?
            .iter()
            .rev()
            .find_map(|v| v["functionResponse"]["id"].as_str()),
        _ => None,
    }
    .filter(|id| !id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_text_follows_the_final_tool_receipt_in_order_and_survives_request_rebuilds() {
        for (protocol, raw) in [
            (
                ApiProtocol::OpenAiChat,
                json!({"messages":[{"role":"tool","tool_call_id":"x","content":"one"},{"role":"tool","tool_call_id":"y","content":"two"}]}),
            ),
            (
                ApiProtocol::OpenAiResponses,
                json!({"input":[{"type":"function_call_output","call_id":"x","output":"one"},{"type":"custom_tool_call_output","call_id":"y","output":"two"},{"type":"additional_tools","tools":[]}]}),
            ),
            (
                ApiProtocol::Anthropic,
                json!({"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"x","content":"one"},{"type":"tool_result","tool_use_id":"y","content":"two"}]}]}),
            ),
            (
                ApiProtocol::Gemini,
                json!({"contents":[{"role":"user","parts":[{"functionResponse":{"id":"y","name":"test","response":{"text":"two"}}}]}]}),
            ),
        ] {
            let feedback = UserUpdates::default();
            for (seq, text) in [(12, "原话B"), (11, "原话A")] {
                feedback.push(seq, text.into());
            }
            let mut unrelated = json!({"messages":[{"role":"user","content":"other"}]});
            feedback.attach(&protocol, &mut unrelated);
            assert_eq!(feedback.latest().unwrap().0, 12);
            for _ in 0..2 {
                let mut request = raw.clone();
                feedback.attach(&protocol, &mut request);
                let text = request.to_string();
                assert_eq!(text.matches("原话A").count(), 1);
                assert_eq!(text.matches("原话B").count(), 1);
                assert!(text.find("two").unwrap() < text.find("原话A").unwrap());
                assert!(text.find("原话A").unwrap() < text.find("原话B").unwrap());
                assert!(feedback.latest().is_none());
            }
        }
    }

    #[test]
    fn neither_a_peer_post_nor_an_arbitrary_cursor_acknowledges_a_user_message() {
        let feedback = UserUpdates::default();
        feedback.push(9, "原文".into());
        feedback.acknowledge(
            &json!({"cursor":500,"messages":[{"sequence":9,"runId":"sender","plan":"feedback"}]}),
        );
        assert!(feedback.latest().is_some());
        feedback.acknowledge(
            &json!({"discussion":[{"sequence":9,"runId":"","plan":"feedback","text":"原文"}]}),
        );
        assert!(feedback.latest().is_none());
    }

    #[test]
    fn a_plan_receipt_replaces_only_the_matching_injected_update() {
        let feedback = UserUpdates::default();
        let raw = json!({"messages":[{"role":"tool","tool_call_id":"x","content":"ok"}]});
        feedback.push(7, "第一条".into());
        feedback.push(8, "第二条".into());
        feedback.attach(&ApiProtocol::OpenAiChat, &mut raw.clone());
        feedback.acknowledge(&json!({"plan":{"id":7,"feedback":"第二条"}}));
        feedback.acknowledge(&json!({"plan":{"id":8,"feedback":"第二条"}}));
        let mut rebuilt = raw;
        feedback.attach(&ApiProtocol::OpenAiChat, &mut rebuilt);
        assert_eq!(rebuilt["messages"].as_array().unwrap().len(), 2);
        assert_eq!(rebuilt["messages"][1]["content"], "第一条");
    }
}
