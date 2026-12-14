use base64::{Engine, engine::general_purpose::STANDARD};
use hanaloom_core::{ApiProtocol, AppError, ChatImageData};
use serde_json::{Value, json};
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(super) struct ImageTransfer {
    batch: OnceLock<(String, Vec<Value>)>,
    delivered: AtomicBool,
}

impl ImageTransfer {
    pub fn prompt(
        &self,
        protocol: &ApiProtocol,
        text: &str,
        images: &[ChatImageData],
    ) -> Result<String, AppError> {
        let marker = format!("HANALOOM_IMAGES_{}", uuid::Uuid::new_v4().simple());
        let blocks = images.iter().map(|img| {
            let data = STANDARD.encode(&img.bytes);
            match protocol {
                ApiProtocol::Anthropic => json!({"type":"image","source":{"type":"base64","media_type":img.mime,"data":data}}),
                ApiProtocol::Gemini => json!({"inlineData":{"mimeType":img.mime,"data":data}}),
                ApiProtocol::OpenAiChat => json!({"type":"image_url","image_url":{"url":format!("data:{};base64,{data}",img.mime)}}),
                ApiProtocol::OpenAiResponses => json!({"type":"input_image","image_url":format!("data:{};base64,{data}",img.mime)}),
            }
        }).collect();
        self.batch
            .set((marker.clone(), blocks))
            .map_err(|_| AppError::new("image_route", "本次图片传输已开始。"))?;
        Ok(format!("{marker}\n{text}"))
    }

    /// 标识仅在本轮 CLI 的用户提示中出现。系统消息、后台请求和工具结果不会获得图片。
    pub fn attach(&self, protocol: &ApiProtocol, input: &mut Value) -> bool {
        let Some((marker, images)) = self.batch.get() else {
            return false;
        };
        let (list, field) = match protocol {
            ApiProtocol::OpenAiResponses => ("input", "content"),
            ApiProtocol::Gemini => ("contents", "parts"),
            _ => ("messages", "content"),
        };
        if *protocol == ApiProtocol::OpenAiResponses
            && let Some(message) = input[list].as_str()
        {
            if !message.contains(marker.as_str()) {
                return false;
            }
            input[list] = json!([{"role":"user","content":message}]);
        }
        let Some(messages) = input[list].as_array_mut() else {
            return false;
        };
        for message in messages.iter_mut().rev().filter(|m| {
            m["role"] == "user" || (*protocol == ApiProtocol::Gemini && m["role"].is_null())
        }) {
            let content = &mut message[field];
            let text_type = if *protocol == ApiProtocol::OpenAiResponses {
                "input_text"
            } else {
                "text"
            };
            if let Some(text) = content.as_str() {
                if !text.contains(marker.as_str()) {
                    continue;
                }
                *content = json!([{"type":text_type,"text":text}]);
            }
            let Some(parts) = content.as_array_mut() else {
                continue;
            };
            for block in parts.iter_mut() {
                if *protocol != ApiProtocol::Gemini && block["type"] != text_type {
                    continue;
                }
                let Some(text) = block["text"].as_str() else {
                    continue;
                };
                if text.contains(marker.as_str()) {
                    block["text"] = json!(text.replace(marker, ""));
                    parts.extend_from_slice(images);
                    return true;
                }
            }
        }
        false
    }

    pub fn confirm(&self) {
        self.delivered.store(true, Ordering::Release);
    }
    pub fn missing(&self) -> bool {
        self.batch.get().is_some() && !self.delivered.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_only_enter_the_marked_user_message_in_each_wire_format() {
        let image = ChatImageData {
            mime: "image/png".into(),
            bytes: vec![1, 2, 3],
        };
        for protocol in [
            ApiProtocol::OpenAiChat,
            ApiProtocol::OpenAiResponses,
            ApiProtocol::Anthropic,
            ApiProtocol::Gemini,
        ] {
            let transfer = ImageTransfer::default();
            let text = transfer
                .prompt(&protocol, "看图", std::slice::from_ref(&image))
                .unwrap();
            let (list, field) = match protocol {
                ApiProtocol::OpenAiResponses => ("input", "content"),
                ApiProtocol::Gemini => ("contents", "parts"),
                _ => ("messages", "content"),
            };
            let original = json!({"role":"assistant",field:[{"type":"text","text":text}]});
            let mut request = json!({list:[original.clone()]});
            assert!(!transfer.attach(&protocol, &mut request));
            let user = if protocol == ApiProtocol::Gemini {
                json!({"parts":[{"text":text}]})
            } else {
                json!({"role":"user","content":text})
            };
            request[list].as_array_mut().unwrap().push(user);
            assert!(transfer.attach(&protocol, &mut request));
            assert_eq!(request[list][0], original);
            assert_eq!(
                request[list][1][field][0]["text"].as_str().unwrap().trim(),
                "看图"
            );
            assert!(request[list][1][field][1].to_string().contains("AQID"));
            assert!(transfer.missing());
            transfer.confirm();
            assert!(!transfer.missing());
        }
    }
}
