import { invoke } from "@tauri-apps/api/core";
import { ChartNoAxesColumn, ChevronLeft, ChevronRight, Clock3 } from "lucide-react";
import { useEffect, useState } from "react";
import { Modal } from "../../components/Modal";
import type { Session, SessionUsage, Snapshot } from "../../generated/contracts";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { errorMessage } from "../../state/useApplication";
import { usageTime } from "./usageTime";
import "./session-usage.css";

const number = new Intl.NumberFormat("zh-CN");
const date = new Intl.DateTimeFormat("zh-CN", {
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});
const amount = (n: number | null) => (n === null ? "未上报" : number.format(n));

function UsageDetails({ session }: { session: Session }) {
  const [sample, setSample] = useState<{ data: SessionUsage; at: number }>();
  const [error, setError] = useState("");
  const [tick, setTick] = useState(0);
  const [limit, setLimit] = useState(8);
  const data = sample?.data;
  useEffect(() => {
    const reads = watchChanges({
      subscribe: chatChanges(session.id),
      read: () => invoke<SessionUsage>("session_usage", { sessionId: session.id }),
      update: (data) => {
        setSample({ data, at: performance.now() });
        setError("");
        return data.active;
      },
      delay: 1800,
      onError: (e) => setError(errorMessage(e)),
    });
    return () => reads.dispose();
  }, [session.id]);
  useEffect(() => {
    if (!data?.active) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) setTick(performance.now());
    }, 1000);
    return () => clearInterval(timer);
  }, [data?.active]);
  if (!sample || !data)
    return error ? <p role="alert">{error}</p> : <p role="status">正在读取用量…</p>;
  if (!data.counts.runs) return <p>这个会话尚未运行。</p>;
  const duration = (value: number | null, active: boolean) =>
    usageTime(value === null ? null : value + (active ? Math.max(0, tick - sample.at) : 0));
  const { counts } = data;
  return (
    <>
      {error && <p role="alert">{error}</p>}
      <div className="usage-session-heading">
        <span title={session.title}>{session.title}</span>
        {data.active && <small>运行中</small>}
      </div>
      <dl className="usage-session-main">
        <div>
          <dt>{data.partialTokens && counts.total !== null ? "已上报 Token" : "总 Token"}</dt>
          <dd>{amount(counts.total)}</dd>
        </div>
        <div>
          <dt>
            <Clock3 size={14} />
            {data.partialTime ? "已记录耗时" : "累计耗时"}
          </dt>
          <dd>{duration(data.elapsedMs, data.active)}</dd>
        </div>
      </dl>
      <dl className="usage-session-breakdown">
        <div>
          <dt>输入</dt>
          <dd>{amount(counts.input)}</dd>
        </div>
        <div>
          <dt>输出</dt>
          <dd>{amount(counts.output)}</dd>
        </div>
        <div>
          <dt>其中缓存命中</dt>
          <dd>{amount(counts.cached)}</dd>
        </div>
      </dl>
      <section>
        <h3>模型用量</h3>
        {data.models.map((m) => (
          <div className="usage-session-row" key={JSON.stringify([m.providerId, m.modelId])}>
            <span>
              <strong>{m.modelId || "未记录模型"}</strong>
              {m.providerName && <small>{m.providerName}</small>}
            </span>
            <span>
              {amount(m.counts.total)}
              {m.counts.total !== null && " Token"}
            </span>
          </div>
        ))}
      </section>
      {data.requests.length > 1 && (
        <section>
          <h3>每次发送 · 最近在前</h3>
          {data.requests.slice(0, limit).map((r) => (
            <div key={r.runId} className="usage-session-row">
              <span>
                {r.startedAtMs === null ? "时间未记录" : date.format(r.startedAtMs)}
                {r.active && <small>运行中</small>}
              </span>
              <span>
                {amount(r.counts.total)}
                {r.counts.total !== null && " Token"}
                {r.partialTokens && r.counts.total !== null && "（部分）"}
              </span>
              <span>
                {r.partialTime && r.elapsedMs !== null && "约 "}
                {duration(r.elapsedMs, r.active)}
              </span>
            </div>
          ))}
          {data.requests.length > limit && (
            <button type="button" className="text-button" onClick={() => setLimit(limit + 16)}>
              查看更早的记录
            </button>
          )}
        </section>
      )}
      <div className="usage-session-notes">
        {data.partialTime && <p>部分计时记录不完整，仅展示有记录的时间。</p>}
        {data.partialTokens && <p>部分用量尚未上报，合计仅含已知数值。</p>}
        <p>
          缓存命中已包含在输入中。
          {counts.runs > data.requests.length && "用量含协作成员，并行时间只算一次。"}
          {data.requests.length > 1 && "不计两次发送之间的空闲时间。"}
        </p>
      </div>
    </>
  );
}

export function SessionUsageButton({
  session,
  snapshot,
}: {
  session: Session;
  snapshot: Snapshot;
}) {
  const [selected, select] = useState<Session>();
  const children =
    selected?.id === session.id
      ? snapshot.tasks.filter((t) => t.source?.sessionId === session.id)
      : [];
  return (
    <>
      <button
        type="button"
        className="icon-button usage-session-trigger"
        aria-label="会话用量与耗时"
        aria-haspopup="dialog"
        title="会话用量与耗时"
        onClick={() => select(session)}
      >
        <ChartNoAxesColumn size={17} />
        <span>用量</span>
      </button>
      {selected && (
        <Modal
          title="会话用量与耗时"
          className="usage-session-modal"
          onClose={() => select(undefined)}
        >
          <div className="usage-session-body">
            {selected.id !== session.id && (
              <button className="usage-session-link" type="button" onClick={() => select(session)}>
                <ChevronLeft size={15} />
                返回发起会话
              </button>
            )}
            <UsageDetails key={selected.id} session={selected} />
            {children.length > 0 && (
              <section>
                <h3>关联任务 · 单独统计</h3>
                {children.map((t) => {
                  const task = snapshot.sessions.find((s) => s.id === t.sessionId);
                  return (
                    task && (
                      <button
                        className="usage-session-link"
                        key={task.id}
                        type="button"
                        onClick={() => select(task)}
                      >
                        {task.title}
                        <ChevronRight size={15} />
                      </button>
                    )
                  );
                })}
              </section>
            )}
          </div>
        </Modal>
      )}
    </>
  );
}
