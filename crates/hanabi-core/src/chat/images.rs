use crate::{AppError, Store, storage::storage_error};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const TURN_IMAGE_BYTES: usize = 16 * 1024 * 1024;
pub const TURN_IMAGES: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ChatImage {
    pub id: String,
    pub name: String,
}

pub struct ChatImageData {
    pub mime: String,
    pub bytes: Vec<u8>,
}

pub fn supports_chat_images(runtime: &str) -> bool {
    crate::agent_adapter(runtime).is_some()
}

fn unavailable() -> AppError {
    AppError::new(
        "image_missing",
        "图片不可用或已用于另一条消息，请重新添加。",
    )
}

fn too_large() -> AppError {
    AppError::new(
        "image_size",
        "每条消息最多 4 张图片，单张最多 8 MiB，合计不超过 16 MiB。",
    )
}

pub(crate) fn image_mime(name: &str, data: &[u8]) -> Result<&'static str, AppError> {
    if name.trim().is_empty() || name.chars().count() > 255 || data.len() > IMAGE_BYTES {
        return Err(too_large());
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok("image/png")
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        Ok("image/jpeg")
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        Ok("image/webp")
    } else {
        Err(AppError::new(
            "image_format",
            "请使用 PNG、JPEG 或 WebP 图片。",
        ))
    }
}

pub struct IncomingImage {
    image: ChatImage,
    mime: &'static str,
    bytes: Vec<u8>,
}

impl IncomingImage {
    /// 外部客户端重复提交相同请求时，附件标识也必须一致。
    pub fn new(
        request: uuid::Uuid,
        position: usize,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<Self, AppError> {
        use sha2::{Digest, Sha256};
        let mime = image_mime(&name, &bytes)?;
        let digest = Sha256::new()
            .chain_update(request.as_bytes())
            .chain_update((position as u64).to_be_bytes())
            .chain_update((name.len() as u64).to_be_bytes())
            .chain_update(name.as_bytes())
            .chain_update(&bytes)
            .finalize();
        let id = uuid::Uuid::from_slice(&digest[..16])
            .expect("固定长度的 SHA-256 前缀")
            .to_string();
        Ok(Self {
            image: ChatImage { id, name },
            mime,
            bytes,
        })
    }

    pub fn ids(batch: &[Self]) -> Result<Vec<String>, AppError> {
        if batch.len() > TURN_IMAGES
            || batch.iter().map(|i| i.bytes.len()).sum::<usize>() > TURN_IMAGE_BYTES
        {
            return Err(too_large());
        }
        Ok(batch.iter().map(|i| i.image.id.clone()).collect())
    }

    pub(crate) fn insert(db: &Connection, batch: &[Self]) -> Result<(), AppError> {
        for item in batch {
            db.execute(
                "INSERT INTO chat_images(id,name,mime,bytes) VALUES(?1,?2,?3,?4)",
                params![item.image.id, item.image.name, item.mime, item.bytes],
            )?;
        }
        Ok(())
    }
}

impl Store {
    pub fn stage_chat_image(&self, name: &str, data: &[u8]) -> Result<ChatImage, AppError> {
        let mime = image_mime(name, data)?;
        let id = uuid::Uuid::new_v4().to_string();
        self.connection.execute(
            "INSERT INTO chat_images(id,name,mime,bytes) VALUES (?1,?2,?3,?4)",
            params![id, name, mime, data],
        )?;
        Ok(ChatImage {
            id,
            name: name.into(),
        })
    }

    pub fn discard_draft_image(&self, id: &str) -> Result<(), AppError> {
        self.connection.execute(
            "DELETE FROM chat_images WHERE id=?1 AND run_id IS NULL",
            [id],
        )?;
        Ok(())
    }

    pub fn clean_draft_images(&self, keep: &[String]) -> Result<(), AppError> {
        self.connection.execute(
            "DELETE FROM chat_images WHERE run_id IS NULL
           AND id NOT IN (SELECT value FROM json_each(?1))",
            [serde_json::to_string(keep).map_err(storage_error)?],
        )?;
        Ok(())
    }

    /// 重试可以复用原件，调用方需要持有确实包含该图片的运行标识。
    pub fn chat_image_data(&self, run: &str, id: &str) -> Result<ChatImageData, AppError> {
        self.connection.query_row(
            "SELECT mime,bytes FROM chat_images WHERE id=?2 AND EXISTS(
              SELECT 1 FROM chat_runs r,json_each(r.payload,'$.images') i WHERE r.id=?1 AND i.value->>'$.id'=?2)",
            [run,id],|r|Ok(ChatImageData{mime:r.get(0)?,bytes:r.get(1)?})).optional()?.ok_or_else(unavailable)
    }
}

/// 调用方持有消息事务，任一张图片失效时整批回滚。
pub(crate) fn claim(
    db: &Connection,
    run: &str,
    ids: &[String],
) -> Result<Vec<ChatImage>, AppError> {
    if ids.len() > TURN_IMAGES {
        return Err(too_large());
    }
    let mut total = 0;
    let mut result = Vec::with_capacity(ids.len());
    for (position, id) in ids.iter().enumerate() {
        let (name,size):(String,u32)=db.query_row(
            "UPDATE chat_images SET run_id=?1,position=?2 WHERE id=?3 AND run_id IS NULL RETURNING name,length(bytes)",
            params![run,position as i64,id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(unavailable)?;
        total += size as usize;
        if total > TURN_IMAGE_BYTES {
            return Err(too_large());
        }
        result.push(ChatImage {
            id: id.clone(),
            name,
        });
    }
    Ok(result)
}
