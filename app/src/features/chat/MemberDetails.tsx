import { invoke } from "@tauri-apps/api/core";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { useContext, useEffect, useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import { MarkdownBody } from "../../components/MarkdownBody";
import { Modal } from "../../components/Modal";
import { QuoteParagraph } from "../../components/WebPageReader";
import type {
  ChatStatus,
  Member,
  MemberInspection,
  RunTrace,
  UsageTotals,
} from "../../generated/contracts";
import { dateFormat, numberFormat, tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { useIntegrations } from "../../state/integrations";
import { errorMessage } from "../../state/useApplication";
import { permissionLabels } from "../team/permissions";
import { reasoningLabels } from "../team/ReasoningField";
import { SentImages } from "./ChatImages";
import { RunActivity } from "./RunActivity";
import { failedToolStep } from "./toolReceipt";
import "./agent-runs.css";

export const runStatus: Record<ChatStatus, string> = {
  get running() {
    return tr("运行中");
  },
  get cancelling() {
    return tr("正在停止");
  },
  get completed() {
    return tr("已完成");
  },
  get failed() {
    return tr("失败");
  },
  get interrupted() {
    return tr("已中断");
  },
  get paused() {
    return tr("已暂停");
  },
  get cancelled() {
    return tr("已停止");
  },
};
const format = numberFormat();
const traceTime = dateFormat({
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});
function count(value: number | null) {
  return value === null ? tr("未上报") : format.format(value);
}

function TraceList({ items, status }: { items: RunTrace[]; status: ChatStatus }) {
  return (
    <ol className="trace-list">
      {items.map((t) => (
        <li
          key={t.sequence}
          data-kind={t.kind}
          data-failed={
            failedToolStep(t) ||
            (t.kind === "finished" && (status === "failed" || status === "interrupted"))
          }
        >
          <time dateTime={t.at}>{traceTime.format(new Date(t.at))}</time>
          <span>{t.kind === "summary" ? tr("工具返回公开思考摘要") : nativeText(t.detail)}</span>
        </li>
      ))}
    </ol>
  );
}

function Usage({ current, cumulative }: { current: UsageTotals; cumulative: UsageTotals }) {
  const multi = cumulative.runs > 1;
  return (
    <details className="inspection-log inspection-usage">
      <summary>
        {tr("用量明细")}{" "}
        <span>
          {current.total == null ? tr("本次未上报") : tr("本次 {0} Token", count(current.total))}
        </span>
      </summary>
      <table aria-label={tr("Token 用量")}>
        <thead>
          <tr>
            <th scope="col">Token</th>
            <th scope="col">{tr("本次")}</th>
            {multi && <th scope="col">{tr("此 Agent 累计")}</th>}
          </tr>
        </thead>
        <tbody>
          {(
            [
              [tr("输入"), "input"],
              [tr("输出"), "output"],
              [tr("缓存命中"), "cached"],
              [tr("合计"), "total"],
            ] as const
          ).map(([label, field]) => (
            <tr key={field}>
              <th scope="row">{label}</th>
              <td>{count(current[field])}</td>
              {multi && <td>{count(cumulative[field])}</td>}
            </tr>
          ))}
        </tbody>
      </table>
      {cumulative.reportedRuns < cumulative.runs && (
        <p className="field-hint">
          {tr("共运行")} {cumulative.runs} {tr("次，其中")} {cumulative.reportedRuns}{" "}
          {tr("次上报了用量。")}
        </p>
      )}
    </details>
  );
}

export function MemberDetails({
  sessionId,
  member,
  initialRun,
  timeline = false,
  close,
}: {
  sessionId: string;
  member: Pick<Member, "id" | "runtime">;
  initialRun?: string;
  timeline?: boolean;
  close: () => void;
}) {
  const [selected, move] = useState<string | null>(initialRun ?? null);
  const [previousRun, setPreviousRun] = useState(selected);
  const quote = useContext(QuoteParagraph);
  const [loaded, setLoaded] = useState<{
    selected: string | null;
    data: MemberInspection;
  } | null>(null);
  const [error, setError] = useState("");
  const { runtimeName } = useIntegrations();
  if (selected !== previousRun) {
    setPreviousRun(selected);
    setError("");
  }
  useEffect(() => {
    const reads = watchChanges({
      subscribe: chatChanges(sessionId),
      read: () =>
        invoke<MemberInspection>("member_inspection", {
          sessionId,
          memberId: member.id,
          runId: selected,
        }),
      update: (data) => {
        setLoaded({ selected, data });
        setError("");
        // 用量可能由独立的模型请求在 CLI 结束事件之后提交。
        return true;
      },
      delay: 160,
      pollDelay: 4000,
      onError: (e) => setError(errorMessage(e)),
    });
    return reads.dispose;
  }, [sessionId, member.id, selected]);
  const switching = !!loaded && loaded.selected !== selected;
  const data = switching && error ? null : loaded?.data;
  const run = data?.run;
  const summaries = data?.trace.filter((t) => t.kind === "summary") ?? [];
  const body = (
    <div className="inspector-body" aria-busy={switching && !error}>
      {error && <p role="alert">{error}</p>}
      {!data && !error && <p role="status">{tr("正在读取运行记录…")}</p>}
      {data && (
        <>
          <div className="inspector-byline">
            <span className="inspector-icon">
              <AgentIcon runtime={member.runtime} size={22} />
            </span>
            <div>
              <strong>{runtimeName(member.runtime)}</strong>
              <small>
                {run?.resolvedModel?.modelId ??
                  run?.member.model?.modelId ??
                  run?.member.nativeModel?.modelId ??
                  tr("模型未上报")}
              </small>
            </div>
            {run && (
              <span className="run-state" data-run-state={run.status}>
                {runStatus[run.status]}
              </span>
            )}
            {(data.older || data.newer) && (
              <div className="inspection-attempt">
                <button
                  className="icon-button"
                  type="button"
                  aria-label={tr("上一次运行")}
                  disabled={switching || !data.older}
                  onClick={() => move(data.older)}
                >
                  <ChevronLeft size={16} />
                </button>
                <button
                  className="icon-button"
                  type="button"
                  aria-label={tr("下一次运行")}
                  disabled={switching || !data.newer}
                  onClick={() => move(data.newer)}
                >
                  <ChevronRight size={16} />
                </button>
              </div>
            )}
          </div>
          {run ? (
            <div key={run.id} className="inspection-content" data-timeline={timeline}>
              {data.role && (
                <div className="inspection-duty">
                  <strong>{run.member.name}</strong>
                  <span>{data.role}</span>
                </div>
              )}
              <RunActivity
                id={run.id}
                session={sessionId}
                active={run.status === "running" || run.status === "cancelling"}
                current={run.message}
                eager
              />
              {data.entries.map((e) => (
                <details
                  key={e.sequence}
                  className="inspection-message"
                  data-role={e.role}
                  open={!timeline && e.role === "assistant"}
                >
                  <summary>
                    {e.external
                      ? tr("外部 MCP 输入")
                      : e.role === "user"
                        ? tr("收到的消息")
                        : tr("Agent 回复")}
                  </summary>
                  <SentImages runId={e.runId} images={e.images} />
                  <QuoteParagraph.Provider
                    value={
                      quote &&
                      ((tag) => {
                        quote(tag);
                        close();
                      })
                    }
                  >
                    <MarkdownBody
                      text={e.text}
                      sources={e.citations}
                      runId={e.runId}
                      paragraphRefs={e.paragraphRefs}
                    />
                  </QuoteParagraph.Provider>
                </details>
              ))}
              {run.status !== "completed" && (
                <p className="inspection-feedback" data-run-state={run.status}>
                  {nativeText(run.message)}
                </p>
              )}
              <Usage current={data.runUsage} cumulative={data.memberUsage} />
              {data.trace.length > 0 && (
                <details className="inspection-log inspection-trace" open={timeline}>
                  <summary>
                    {tr("运行过程")}{" "}
                    <span>
                      {data.trace.length} {tr("条记录")}
                    </span>
                  </summary>
                  <TraceList items={data.trace} status={run.status} />
                </details>
              )}
              {summaries.length > 0 && (
                <details className="inspection-log">
                  <summary>{tr("公开思考摘要")}</summary>
                  {summaries.map((t) => (
                    <MarkdownBody key={t.sequence} text={t.detail} />
                  ))}
                </details>
              )}
              <details className="inspection-log">
                <summary>
                  {tr("运行设置")} <span>{permissionLabels[run.member.permission]}</span>
                </summary>
                <dl className="inspection-config">
                  <dt>{tr("思考强度")}</dt>
                  <dd>{reasoningLabels[run.member.reasoning]}</dd>
                  {run.runtimeVersion && (
                    <>
                      <dt>{tr("工具版本")}</dt>
                      <dd>{run.runtimeVersion}</dd>
                    </>
                  )}
                  {run.resolvedModel?.providerName && (
                    <>
                      <dt>{tr("模型服务")}</dt>
                      <dd>{run.resolvedModel.providerName}</dd>
                    </>
                  )}
                </dl>
              </details>
            </div>
          ) : (
            <p className="field-hint">{tr("该 Agent 尚未开始运行。")}</p>
          )}
        </>
      )}
    </div>
  );
  if (timeline) return body;
  return (
    <Modal
      title={run?.peer ? tr("协作详情") : tr("运行详情")}
      onClose={close}
      className="member-inspector"
    >
      {body}
    </Modal>
  );
}
