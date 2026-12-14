use crate::{AppError, Store};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

mod session;
pub use session::{RequestUsage, SessionUsage};

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS model_usage (
    run_id TEXT NOT NULL, sample_id TEXT NOT NULL,
    input INTEGER, output INTEGER, total INTEGER, cached INTEGER,
    PRIMARY KEY(run_id,sample_id)
);
CREATE INDEX IF NOT EXISTS run_usage_groups ON chat_runs(
    json_extract(payload,'$.member.runtime'),
    coalesce(json_extract(payload,'$.resolvedModel.providerId'),json_extract(payload,'$.member.model.providerId'),json_extract(payload,'$.member.nativeModel.profileId')),
    coalesce(json_extract(payload,'$.resolvedModel.modelId'),json_extract(payload,'$.member.model.modelId'),json_extract(payload,'$.member.nativeModel.modelId')),
    json_extract(payload,'$.resolvedModel.providerName'),id
);";

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageModel {
    /// 仅记录这次启动实际传给 CLI 的上下文窗口参数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cli_context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preset: Option<crate::RunModelPreset>,
    pub provider_id: String,
    pub provider_name: String,
    pub model_id: String,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TokenReport {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub total: Option<i64>,
    pub cached: Option<i64>,
}

#[derive(Debug, Default, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    pub runs: u32,
    pub reported_runs: u32,
    pub cache_runs: u32,
    #[ts(type = "number | null")]
    pub input: Option<i64>,
    #[ts(type = "number | null")]
    pub output: Option<i64>,
    #[ts(type = "number | null")]
    pub total: Option<i64>,
    #[ts(type = "number | null")]
    pub cached: Option<i64>,
    #[ts(type = "number | null")]
    pub cache_input: Option<i64>,
}

impl UsageTotals {
    fn add(&mut self, other: &Self) {
        fn accumulate(target: &mut Option<i64>, value: Option<i64>) {
            if let Some(value) = value {
                *target.get_or_insert(0) += value;
            }
        }
        self.runs += other.runs;
        self.reported_runs += other.reported_runs;
        self.cache_runs += other.cache_runs;
        accumulate(&mut self.input, other.input);
        accumulate(&mut self.output, other.output);
        accumulate(&mut self.total, other.total);
        accumulate(&mut self.cached, other.cached);
        accumulate(&mut self.cache_input, other.cache_input);
    }
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    pub provider_id: Option<String>,
    pub provider_name: Option<String>,
    pub model_id: Option<String>,
    pub counts: UsageTotals,
}

#[derive(Debug, Serialize, TS)]
pub struct AgentUsage {
    pub runtime: String,
    pub counts: UsageTotals,
    pub models: Vec<ModelUsage>,
}

#[derive(Debug, Serialize, TS)]
pub struct RunUsagePoint {
    pub sequence: u32,
    pub runtime: String,
    #[ts(type = "number | null")]
    pub total: Option<i64>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageOverview {
    pub counts: UsageTotals,
    pub agents: Vec<AgentUsage>,
    pub recent_runs: Vec<RunUsagePoint>,
}

impl Store {
    /// 同一回合的最终快照重复到达时覆盖；路由中真正发出的每次请求使用独立标识。
    pub fn record_usage(
        &mut self,
        run_id: &str,
        sample_id: &str,
        report: TokenReport,
    ) -> Result<(), AppError> {
        let total = report
            .total
            .or_else(|| report.input?.checked_add(report.output?));
        if report.input.is_none() && report.output.is_none() && total.is_none() {
            return Ok(());
        }
        let cached = report
            .cached
            .filter(|&n| report.input.is_some_and(|input| n <= input));
        self.connection.execute(
            "INSERT INTO model_usage(run_id,sample_id,input,output,total,cached)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(run_id,sample_id) DO UPDATE SET input=excluded.input,output=excluded.output,total=excluded.total,cached=excluded.cached",
            params![run_id,sample_id,report.input,report.output,total,cached],
        )?;
        Ok(())
    }

    pub fn usage_overview(&self) -> Result<UsageOverview, AppError> {
        if !self.connection.is_autocommit() {
            return Self::usage_in_snapshot(&self.connection);
        }
        let read = self.connection.unchecked_transaction()?;
        Self::usage_in_snapshot(&read)
    }

    pub(crate) fn usage_in_snapshot(
        read: &rusqlite::Connection,
    ) -> Result<UsageOverview, AppError> {
        // 每个运行先聚合到一行，旧运行也进入覆盖范围。缓存分母仅取同一请求的可比输入。
        let mut statement = read.prepare(
            "WITH samples AS (
                SELECT run_id, sum(input) i, sum(output) o, sum(total) t, sum(cached) c,
                       sum(CASE WHEN cached IS NOT NULL THEN input END) eligible
                FROM model_usage GROUP BY run_id
             ), runs AS (
                SELECT id, json_extract(payload,'$.member.runtime') runtime,
                       coalesce(json_extract(payload,'$.resolvedModel.providerId'), json_extract(payload,'$.member.model.providerId'),json_extract(payload,'$.member.nativeModel.profileId')) provider,
                       json_extract(payload,'$.resolvedModel.providerName') name,
                       coalesce(json_extract(payload,'$.resolvedModel.modelId'),json_extract(payload,'$.member.model.modelId'),json_extract(payload,'$.member.nativeModel.modelId')) model
                FROM chat_runs INDEXED BY run_usage_groups
             )
             SELECT runtime,provider,max(name),model,count(*),count(run_id),count(c),
                    sum(i),sum(o),sum(t),sum(c),sum(eligible)
             FROM runs LEFT JOIN samples ON id=run_id
             GROUP BY runtime,provider,model ORDER BY runtime,model,provider"
        )?;
        let rows = statement.query_map([], |r| {
            let counts = UsageTotals {
                runs: r.get(4)?,
                reported_runs: r.get(5)?,
                cache_runs: r.get(6)?,
                input: r.get(7)?,
                output: r.get(8)?,
                total: r.get(9)?,
                cached: r.get(10)?,
                cache_input: r.get(11)?,
            };
            Ok((
                r.get::<_, String>(0)?,
                ModelUsage {
                    provider_id: r.get(1)?,
                    provider_name: r.get(2)?,
                    model_id: r.get(3)?,
                    counts,
                },
            ))
        })?;
        let mut agents = BTreeMap::new();
        let mut counts = UsageTotals::default();
        for row in rows {
            let (runtime, model) = row?;
            let agent = agents.entry(runtime.clone()).or_insert_with(|| AgentUsage {
                runtime,
                counts: UsageTotals::default(),
                models: Vec::new(),
            });
            agent.counts.add(&model.counts);
            counts.add(&model.counts);
            agent.models.push(model);
        }
        // 每次启动只写一条 user 消息。按其游标取最近的运行，无须解码对话内容或推算日期。
        let mut recent = read.prepare(
            "SELECT e.sequence, json_extract(r.payload,'$.member.runtime'),
                    (SELECT sum(total) FROM model_usage WHERE run_id=e.run_id)
             FROM chat_entries e JOIN chat_runs r ON r.id=e.run_id
             WHERE e.role='user' ORDER BY e.sequence DESC LIMIT 32",
        )?;
        let mut recent_runs = recent
            .query_map([], |row| {
                Ok(RunUsagePoint {
                    sequence: row.get(0)?,
                    runtime: row.get(1)?,
                    total: row.get(2)?,
                })
            })
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)?;
        recent_runs.reverse();
        Ok(UsageOverview {
            counts,
            agents: agents.into_values().collect(),
            recent_runs,
        })
    }
}
