import { invoke } from "@tauri-apps/api/core";
import { ChevronRight } from "lucide-react";
import { useEffect, useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import type { AgentUsage, UsageOverview } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { useIntegrations } from "../../state/integrations";
import { errorMessage, native } from "../../state/useApplication";
import { cacheRate, percent, tokens, UsageSummary } from "./UsageSummary";
import "./overview.css";

const measures = {
  get total() {
    return tr("总量");
  },
  get input() {
    return tr("输入");
  },
  get output() {
    return tr("输出");
  },
} as const;
type Measure = keyof typeof measures;

function ModelDetails({ agent }: { agent: AgentUsage }) {
  return (
    <div className="usage-models">
      <p>
        {agent.counts.runs} {tr("次运行 ·")} {agent.counts.reportedRuns} {tr("次上报用量 ·")}{" "}
        {agent.counts.cacheRuns} {tr("次上报缓存")}
      </p>
      <table>
        <thead>
          <tr>
            {[tr("模型 / 服务"), tr("总 Token"), tr("输入"), tr("输出"), tr("缓存命中率")].map(
              (label) => (
                <th key={label} scope="col">
                  {label}
                </th>
              ),
            )}
          </tr>
        </thead>
        <tbody>
          {agent.models.map((model) => {
            const rate = cacheRate(model.counts);
            return (
              <tr key={JSON.stringify([model.providerId, model.modelId])}>
                <th scope="row">
                  {model.modelId ?? tr("历史模型未知")}
                  <small title={model.providerId ?? undefined}>
                    {model.providerName ?? model.providerId ?? tr("历史服务未知")}
                  </small>
                </th>
                <td>{tokens(model.counts.total)}</td>
                <td>{tokens(model.counts.input)}</td>
                <td>{tokens(model.counts.output)}</td>
                <td>{rate === null ? tr("暂无数据") : percent.format(rate)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

export function RunOverview() {
  const { runtimeName } = useIntegrations();
  const [data, setData] = useState<UsageOverview>();
  const [error, setError] = useState("");
  const [measure, setMeasure] = useState<Measure>("total");
  useEffect(() => {
    if (!native) return;
    const reads = watchChanges({
      subscribe: chatChanges(),
      read: () => invoke<UsageOverview>("usage_overview"),
      update: (latest) => {
        setData(latest);
        setError("");
        return false;
      },
      delay: 250,
      onError: (e) => setError(errorMessage(e)),
    });
    return reads.dispose;
  }, []);

  if (!data)
    return (
      <p className="overview-state" role={error ? "alert" : "status"}>
        {error || (native ? tr("正在读取本机运行记录…") : tr("在桌面应用中查看本机运行记录。"))}
      </p>
    );
  const ranked = [...data.agents].sort(
    (a, b) => (b.counts[measure] ?? -1) - (a.counts[measure] ?? -1),
  );
  const sum = data.counts[measure];
  return (
    <section className="usage-overview" aria-label={tr("运行概览")}>
      {error && (
        <p className="inline-message" role="alert">
          {error}
        </p>
      )}
      <UsageSummary data={data} runtimeName={runtimeName} />
      {ranked.length > 0 ? (
        <section className="usage-ranking" aria-labelledby="usage-ranking-title">
          <header>
            <h2 id="usage-ranking-title">{tr("Agent 用量")}</h2>
            <fieldset className="usage-switch" aria-label={tr("Agent 用量指标")}>
              {(Object.keys(measures) as Measure[]).map((key) => (
                <button
                  key={key}
                  type="button"
                  aria-pressed={measure === key}
                  onClick={() => setMeasure(key)}
                >
                  {measures[key]}
                </button>
              ))}
            </fieldset>
          </header>
          <div className="usage-columns" aria-hidden="true">
            <span>{tr("Agent 工具")}</span>
            <span>{tr("占已上报用量")}</span>
            <span>Token</span>
          </div>
          {ranked.map((agent) => {
            const value = agent.counts[measure];
            const share = value !== null && sum ? value / sum : null;
            return (
              <details key={agent.runtime} className="usage-agent">
                <summary>
                  <span className="usage-agent-label">
                    <AgentIcon runtime={agent.runtime} size={22} />
                    <strong>{runtimeName(agent.runtime)}</strong>
                  </span>
                  <span className="usage-distribution">
                    <span className="usage-bar" aria-hidden="true">
                      {share !== null && <i style={{ width: `${share * 100}%` }} />}
                    </span>
                    <span className="usage-share-value">
                      {share === null ? "—" : percent.format(share)}
                    </span>
                  </span>
                  <span className="usage-agent-value">{tokens(value)}</span>
                  <ChevronRight size={15} aria-hidden="true" />
                </summary>
                <ModelDetails agent={agent} />
              </details>
            );
          })}
        </section>
      ) : (
        <p className="usage-empty">{tr("完成一次会话后，这里会显示各个 Agent 的用量。")}</p>
      )}
    </section>
  );
}
