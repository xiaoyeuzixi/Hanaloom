use super::{PreparedChat, events::Format};
use base64::{Engine, engine::general_purpose::STANDARD};
use hanaloom_core::{AppError, ChatImageData, Member};
use serde_json::json;
use std::borrow::Cow;

impl PreparedChat {
    pub(crate) fn check_images(&self, member: &Member) -> Result<(), AppError> {
        if !hanaloom_core::supports_chat_images(&member.runtime.0) {
            return Err(AppError::new(
                "image_adapter",
                "当前 Agent 暂不接收图片，请更换 Agent 或移除图片。",
            ));
        }
        if self
            .resolved_model
            .preset
            .as_ref()
            .and_then(|p| p.image_input)
            == Some(false)
        {
            return Err(AppError::new(
                "image_model",
                "当前模型已设置为仅文本，请更换模型或移除图片。",
            ));
        }
        Ok(())
    }

    pub(super) fn image_prompt<'a>(
        &mut self,
        prompt: &'a str,
        images: &[ChatImageData],
    ) -> Result<Cow<'a, str>, AppError> {
        if images.is_empty() {
            return Ok(Cow::Borrowed(prompt));
        }
        match self.format {
            Format::Native => {
                super::harness::image_prompt(self._profile.path(), prompt, images).map(Cow::Owned)
            }
            // 自定义服务直接在本轮协议请求中携带原图，避免 CLI 按内置型号目录过滤图像。
            // 登录账号继续由 CLI 原生传图，认证材料始终留在其账号目录。
            Format::Codex if self.route.is_none() => {
                for (index, image) in images.iter().enumerate() {
                    let extension = match image.mime.as_str() {
                        "image/png" => "png",
                        "image/jpeg" => "jpg",
                        "image/webp" => "webp",
                        _ => return Err(AppError::new("image_format", "不支持此图片格式。")),
                    };
                    // CLI 在自己的隔离目录取得本轮副本，原路径和原文件名均无需提供给模型。
                    let path = self
                        ._profile
                        .path()
                        .join(format!("input-{index}.{extension}"));
                    std::fs::write(&path, &image.bytes)
                        .map_err(|_| AppError::new("image_file", "无法准备本轮图片。"))?;
                    self.command.arg("--image").arg(path);
                }
                Ok(Cow::Borrowed(prompt))
            }
            Format::Claude => {
                self.command.args(["--input-format", "stream-json"]);
                let mut blocks: Vec<_> = images.iter().map(|image| json!({
                    "type":"image","source":{"type":"base64","media_type":image.mime,"data":STANDARD.encode(&image.bytes)}
                })).collect();
                blocks.push(json!({"type":"text","text":prompt}));
                let message = json!({"type":"user","message":{"role":"user","content":blocks}});
                Ok(Cow::Owned(format!("{message}\n")))
            }
            _ => {
                let route = self.route.as_ref().ok_or_else(|| {
                    AppError::new("image_adapter", "当前 Agent 缺少图片传输接口。")
                })?;
                route
                    .images
                    .prompt(&route.downstream, prompt, images)
                    .map(Cow::Owned)
            }
        }
    }
}
