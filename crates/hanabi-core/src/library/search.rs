use crate::{AppError, Store, storage::storage_error};
use rusqlite::named_params;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

const PAGE_SIZE: usize = 40;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryCursor {
    pub position: u32,
}

#[derive(Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryQuery {
    pub query: String,
    pub cursor: Option<HistoryCursor>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryHit {
    pub session_id: String,
    pub sequence: u32,
    pub speaker: String,
    pub runtime: Option<String>,
    pub leading: String,
    pub matched: String,
    pub trailing: String,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryResults {
    pub hits: Vec<HistoryHit>,
    pub next_cursor: Option<HistoryCursor>,
}

impl Store {
    pub fn history_before(&self, session: &str, sequence: u32) -> Result<Option<u32>, AppError> {
        let mut stmt=self.connection.prepare_cached(
            "SELECT sequence FROM chat_entries WHERE session_id=?1 AND sequence>=?2 ORDER BY sequence LIMIT 51"
        )?;
        let positions = stmt
            .query_map((session, sequence), |r| r.get::<_, u32>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if positions.first() != Some(&sequence) {
            return Err(AppError::new(
                "history_missing",
                "这条消息已移除，请重新搜索。",
            ));
        }
        Ok((positions.len() == 51).then(|| positions[25]))
    }

    pub fn search_history(
        &self,
        input: &HistoryQuery,
        archived: bool,
        sessions: Option<&[String]>,
    ) -> Result<HistoryResults, AppError> {
        self.find_history(input, archived, sessions, false)
    }

    pub(crate) fn find_history(
        &self,
        input: &HistoryQuery,
        archived: bool,
        sessions: Option<&[String]>,
        external: bool,
    ) -> Result<HistoryResults, AppError> {
        let query = input.query.trim();
        if query.is_empty() || query.chars().count() > 128 || query.contains('\0') {
            return Err(AppError::new(
                "history_query",
                "请输入 1 至 128 个字符的搜索词。",
            ));
        }
        let scope = sessions
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_error)?;
        let before = input.cursor.map_or(i64::MAX, |c| i64::from(c.position));
        let mut stmt = self.connection.prepare_cached(include_str!("search.sql"))?;
        let mut hits = stmt
            .query_map(
                named_params! {
                    ":query":query,":sessions":scope,":archived":archived,":external":external,
                    ":before":before,":limit":(PAGE_SIZE+1) as i64,
                },
                |r| {
                    Ok(HistoryHit {
                        sequence: r.get(0)?,
                        session_id: r.get(1)?,
                        speaker: r.get(2)?,
                        runtime: r.get(3)?,
                        leading: r.get(4)?,
                        matched: r.get(5)?,
                        trailing: r.get(6)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let more = hits.len() > PAGE_SIZE;
        hits.truncate(PAGE_SIZE);
        let next_cursor = hits.last().filter(|_| more).map(|h| HistoryCursor {
            position: h.sequence,
        });
        Ok(HistoryResults { hits, next_cursor })
    }
}
