use super::{ModelUsage, UsageTotals};
use crate::{AppError, Store};
use serde::Serialize;
use std::collections::BTreeMap;
use ts_rs::TS;

/// 用户一次发送及其直属和间接协作者共用同一个起止区间。
#[derive(Debug, Default, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RequestUsage {
    pub run_id: String,
    pub counts: UsageTotals,
    pub active: bool,
    #[ts(type = "number | null")]
    pub started_at_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub elapsed_ms: Option<i64>,
    pub partial_time: bool,
    pub partial_tokens: bool,
}

#[derive(Debug, Default, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionUsage {
    pub counts: UsageTotals,
    pub active: bool,
    #[ts(type = "number | null")]
    pub elapsed_ms: Option<i64>,
    pub partial_time: bool,
    pub partial_tokens: bool,
    pub models: Vec<ModelUsage>,
    pub requests: Vec<RequestUsage>,
}

// 先用会话和协作索引圈定运行，再分别查用量与时间。不要把请求样本和工具事件直接相连。
// 每个根运行只有一条用户输入。唤醒沿用原运行，故结束时间取最后一次结束事件。
const QUERY: &str = r#"
WITH scoped AS (
    SELECT DISTINCT run_id id, run_id root FROM chat_entries WHERE session_id=?1 AND role='user'
    UNION ALL
    SELECT run_id,root_run FROM agent_links WHERE root_session=?1 AND session_id<>?1
), samples AS (
    SELECT s.id,s.root,count(u.run_id)>0 reported,count(u.total)<count(u.run_id) partial,
           sum(u.input) i,sum(u.output) o,sum(u.total) t,sum(u.cached) c,
           sum(CASE WHEN u.cached IS NOT NULL THEN u.input END) eligible
    FROM scoped s LEFT JOIN model_usage u ON u.run_id=s.id GROUP BY s.id
)
SELECT s.root, r.status, s.reported,s.partial,s.i,s.o,s.t,s.c,s.eligible,
       coalesce(r.payload->>'$.resolvedModel.providerId',r.payload->>'$.member.model.providerId',r.payload->>'$.member.nativeModel.profileId'),
       r.payload->>'$.resolvedModel.providerName',
       coalesce(r.payload->>'$.resolvedModel.modelId',r.payload->>'$.member.model.modelId',r.payload->>'$.member.nativeModel.modelId'),
       (SELECT at FROM run_trace WHERE run_id=s.id AND kind='"started"' ORDER BY sequence LIMIT 1),
       CASE WHEN r.status IN ('running','cancelling') THEN strftime('%Y-%m-%dT%H:%M:%fZ','now')
            WHEN r.status='interrupted' THEN
             (SELECT at FROM run_trace WHERE run_id=s.id AND kind NOT IN ('"finished"','"started"') ORDER BY sequence DESC LIMIT 1)
            ELSE (SELECT at FROM run_trace WHERE run_id=s.id AND kind='"finished"' ORDER BY sequence DESC LIMIT 1)
       END
FROM samples s JOIN chat_runs r ON r.id=s.id ORDER BY r.rowid
"#;

fn timestamp(value: Option<String>) -> Option<i64> {
    Some(
        chrono::DateTime::parse_from_rfc3339(&value?)
            .ok()?
            .timestamp_millis(),
    )
}

impl Store {
    /// 只读当前会话。另行创建的任务有独立的会话，不在发起者名下重复计费。
    pub fn session_usage(&self, session: &str) -> Result<SessionUsage, AppError> {
        let mut statement = self.connection.prepare_cached(QUERY)?;
        let mut rows = statement.query([session])?;
        let mut usage = SessionUsage::default();
        let mut requests = BTreeMap::new();
        let mut models = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let root: String = row.get(0)?;
            let status: String = row.get(1)?;
            let cached: Option<i64> = row.get(7)?;
            let counts = UsageTotals {
                runs: 1,
                reported_runs: row.get(2)?,
                cache_runs: u32::from(cached.is_some()),
                input: row.get(4)?,
                output: row.get(5)?,
                total: row.get(6)?,
                cached,
                cache_input: row.get(8)?,
            };
            let provider_id: Option<String> = row.get(9)?;
            let provider_name = row.get(10)?;
            let model_id: Option<String> = row.get(11)?;
            let model = models
                .entry((provider_id.clone(), model_id.clone()))
                .or_insert_with(|| ModelUsage {
                    provider_id,
                    provider_name: None,
                    model_id,
                    counts: UsageTotals::default(),
                });
            if model.provider_name.is_none() {
                model.provider_name = provider_name;
            }
            model.counts.add(&counts);
            let (request, end) = requests.entry(root.clone()).or_insert_with(|| {
                (
                    RequestUsage {
                        run_id: root,
                        ..Default::default()
                    },
                    None::<i64>,
                )
            });
            request.counts.add(&counts);
            request.active |= matches!(status.as_str(), "running" | "cancelling");
            request.partial_tokens |= counts.total.is_none() || row.get::<_, bool>(3)?;
            let start = timestamp(row.get(12)?);
            let stop = timestamp(row.get(13)?);
            // 异常退出后的 finished 由下次打开应用补写，只能计到最后一次可证实的活动。
            request.partial_time |= status == "interrupted";
            if let (Some(a), Some(b)) = (start, stop)
                && b >= a
            {
                request.started_at_ms = Some(request.started_at_ms.map_or(a, |v| v.min(a)));
                *end = Some(end.map_or(b, |v| v.max(b)));
            } else {
                request.partial_time = true;
            }
        }
        usage.models = models.into_values().collect();
        usage
            .models
            .sort_by_key(|m| std::cmp::Reverse(m.counts.total));
        for (mut request, end) in requests.into_values() {
            usage.counts.add(&request.counts);
            usage.active |= request.active;
            usage.partial_time |= request.partial_time;
            usage.partial_tokens |= request.partial_tokens;
            request.elapsed_ms = request.started_at_ms.zip(end).map(|(a, b)| b - a);
            usage.requests.push(request);
        }
        usage.requests.sort_by_key(|r| r.started_at_ms);
        // 跨消息取时间区间的并集。保留用户提交修改前的空档，但不把它计作工作时间。
        let mut through = i64::MIN;
        for request in &usage.requests {
            if let (Some(start), Some(length)) = (request.started_at_ms, request.elapsed_ms) {
                let end = start + length;
                *usage.elapsed_ms.get_or_insert(0) += (end - start.max(through)).max(0);
                through = through.max(end);
            }
        }
        usage.requests.reverse();
        Ok(usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TokenReport;
    use rusqlite::params;

    fn run(store: &Store, id: &str, session: &str, status: &str, model: &str) {
        let payload = serde_json::json!({"member":{"model":{"modelId":model}}}).to_string();
        store
            .connection
            .execute(
                "INSERT INTO chat_runs(id,session_id,status,payload) VALUES(?1,?2,?3,?4)",
                params![id, session, status, payload],
            )
            .unwrap();
        store
            .connection
            .execute(
                "INSERT INTO chat_entries(session_id,run_id,role,text) VALUES(?1,?2,'user','测试')",
                params![session, id],
            )
            .unwrap();
    }

    fn trace(store: &Store, run: &str, kind: &str, at: &str) {
        store
            .connection
            .execute(
                "INSERT INTO run_trace(run_id,kind,detail,at) VALUES(?1,json_quote(?2),'',?3)",
                params![run, kind, format!("2026-01-01T{at}Z")],
            )
            .unwrap();
    }

    #[test]
    fn groups_team_once_excludes_other_sessions_and_skips_idle_time() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("usage.db")).unwrap();
        run(&store, "a", "main", "completed", "alpha");
        run(&store, "b", "sub", "completed", "beta");
        run(&store, "c", "main", "cancelled", "alpha");
        run(&store, "d", "unrelated", "running", "beta");
        store
            .connection
            .execute("INSERT INTO agent_links VALUES('b','sub','a','main')", [])
            .unwrap();
        trace(&store, "a", "started", "10:00:00.000");
        trace(&store, "b", "started", "10:00:01.000");
        trace(&store, "b", "finished", "10:00:02.000");
        trace(&store, "a", "finished", "10:00:03.000");
        trace(&store, "b", "finished", "10:00:04.025");
        trace(&store, "c", "started", "10:40:00.100");
        trace(&store, "c", "finished", "10:40:01.101");
        for (id, sample, value) in [
            ("a", "1", 5),
            ("a", "1", 7),
            ("a", "2", 3),
            ("b", "1", 9),
            ("d", "1", 900),
        ] {
            store
                .record_usage(
                    id,
                    sample,
                    TokenReport {
                        input: Some(value),
                        output: Some(2),
                        cached: Some(1),
                        total: None,
                    },
                )
                .unwrap();
        }
        let usage = store.session_usage("main").unwrap();
        assert!(!usage.active && !usage.partial_time && usage.partial_tokens);
        assert_eq!(usage.counts.runs, 3);
        assert_eq!(usage.counts.reported_runs, 2);
        assert_eq!(usage.counts.total, Some(25));
        assert_eq!(usage.counts.cached, Some(3));
        assert_eq!(usage.elapsed_ms, Some(5026));
        assert_eq!(usage.models.len(), 2);
        assert_eq!(usage.models[0].counts.total, Some(14));
        assert_eq!(usage.requests.len(), 2);
        assert_eq!(usage.requests[0].run_id, "c");
        assert_eq!(usage.requests[0].counts.total, None);
        assert_eq!(usage.requests[1].elapsed_ms, Some(4025));
        assert_eq!(store.session_usage("sub").unwrap().counts.total, Some(11));
        assert!(store.session_usage("unrelated").unwrap().active);
        assert_eq!(store.session_usage("empty").unwrap().elapsed_ms, None);
    }

    #[test]
    fn overlap_and_crash_recovery_do_not_count_extra_time_or_turn_zero_into_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("usage.db")).unwrap();
        run(&store, "a", "main", "interrupted", "alpha");
        run(&store, "b", "main", "failed", "alpha");
        run(&store, "old", "legacy", "completed", "alpha");
        trace(&store, "a", "started", "10:00:00.000");
        trace(&store, "a", "activity", "10:00:05.000");
        trace(&store, "a", "finished", "22:00:00.000");
        trace(&store, "b", "started", "10:00:04.000");
        trace(&store, "b", "finished", "10:00:06.000");
        store
            .record_usage(
                "b",
                "sample",
                TokenReport {
                    total: Some(0),
                    ..Default::default()
                },
            )
            .unwrap();
        let usage = store.session_usage("main").unwrap();
        assert!(usage.partial_time);
        assert_eq!(usage.elapsed_ms, Some(6000));
        assert_eq!(usage.counts.total, Some(0));
        assert_eq!(usage.counts.input, None);
        let old = store.session_usage("legacy").unwrap();
        assert_eq!(old.elapsed_ms, None);
        assert!(old.partial_time && old.partial_tokens);
    }
}
