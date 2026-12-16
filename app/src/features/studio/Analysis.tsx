import {
  BookmarkPlus,
  CheckCircle2,
  ChevronRight,
  CircleAlert,
  MessagesSquare,
} from "lucide-react";
import { useEffect, useState } from "react";
import { MarkdownBody } from "../../components/MarkdownBody";
import { Modal } from "../../components/Modal";
import type {
  AnalysisSource,
  DecisionDraft,
  FindingKind,
  StudioAnalysis,
  StudioQuery,
  StudioRun,
} from "../../generated/contracts";
import { currentLocale, tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { readStudio } from "./shared";

type Props = {
  sessionId: string;
  refresh: StudioQuery;
  initialRun?: string;
  remember: (draft: Partial<DecisionDraft>, runId: string) => void;
};

export function Analysis({ sessionId, refresh, remember, initialRun }: Props) {
  const [report, setReport] = useState<StudioAnalysis | null>();
  const [runId, setRunId] = useState<string | null>(initialRun ?? null);
  const [runs, setRuns] = useState<StudioRun[]>([]);
  const [error, setError] = useState("");
  useEffect(() => {
    let alive = true;
    let timer: number | undefined;
    async function load() {
      try {
        const result = await readStudio(sessionId, { kind: "analysis", runId });
        if (!alive || result.kind !== "analysis") return;
        setReport(result.report);
        setError("");
        if (result.report?.members.some((m) => m.status === "running" || m.status === "cancelling"))
          timer = window.setTimeout(load, 3500);
      } catch (err) {
        if (alive) setError(errorMessage(err));
      }
    }
    if (refresh.kind === "versions") {
      void load();
      void readStudio(sessionId, { kind: "history", before: null })
        .then((result) => {
          if (alive && result.kind === "history") setRuns(result.runs);
        })
        .catch((err) => {
          if (alive) setError(errorMessage(err));
        });
    }
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [sessionId, runId, refresh]);
  return (
    <div className="studio-analysis">
      <div className="studio-capture">
        <p>
          {tr("依据公开发言、正式答复和同版表态在本机整理。线索需核对原文，不会调用模型或投票。")}
        </p>
        {runs.length > 1 && (
          <select
            aria-label={tr("选择讨论记录")}
            value={runId ?? ""}
            onChange={(e) => {
              setReport(undefined);
              setRunId(e.target.value || null);
            }}
          >
            <option value="">{tr("最近一次讨论")}</option>
            {runs.map((r) => (
              <option value={r.runId} key={r.runId}>
                {r.at ? `${new Date(r.at).toLocaleString(currentLocale())} · ` : ""}
                {r.title}
              </option>
            ))}
          </select>
        )}
      </div>
      {error && (
        <p className="studio-error" role="alert">
          {error}
        </p>
      )}
      {!error && report === undefined && <p>{tr("正在整理讨论记录…")}</p>}
      {report === null && (
        <div className="studio-empty">
          <span>
            <MessagesSquare size={26} />
          </span>
          <h3>{tr("还没有可分析的讨论")}</h3>
          <p>{tr("任务开始后，可在这里核对每位成员的公开观点和依据。")}</p>
        </div>
      )}
      {report && <Report key={report.runId} report={report} remember={remember} />}
    </div>
  );
}

function Report({ report, remember }: { report: StudioAnalysis; remember: Props["remember"] }) {
  const [opened, setOpened] = useState<AnalysisSource>();
  const [filter, setFilter] = useState("");
  const [expanded, setExpanded] = useState("");
  const { members, sources, findings, proposal, unanimous, missing } = report;
  const people = new Map(members.map((m) => [m.runId, m]));
  const current = sources.find((s) => s.kind === "proposal" && s.sequence === proposal);
  const previous = [...sources]
    .reverse()
    .find((s) => s.kind === "proposal" && s.sequence !== proposal);
  const count = members.filter((m) => m.agreed).length;
  const objections = members.filter((m) => m.objected).length;
  function attribution(s: AnalysisSource) {
    const member = people.get(s.runId);
    return [
      member?.name,
      member?.model,
      s.kind === "reply" ? tr("最终答复 #{0}", s.sequence) : tr("发言 #{0}", s.sequence),
    ]
      .filter(Boolean)
      .join(" · ");
  }
  function record() {
    const seen = new Set<string>();
    const reasons = findings
      .filter((f) => {
        if (
          !["evidence", "condition", "objection", "earlierObjection"].includes(f.kind) ||
          seen.has(f.quote)
        )
          return false;
        seen.add(f.quote);
        return true;
      })
      .slice(0, 5)
      .map((f) => `${people.get(sources[f.source]?.runId ?? "")?.name ?? ""} · ${f.quote}`);
    remember(
      {
        choice: unanimous && current ? current.text.slice(0, 500) : "",
        reason: reasons.join("\n").slice(0, 6000),
        alternative: unanimous && previous ? previous.text.slice(0, 6000) : "",
      },
      report.runId,
    );
  }
  const groups: { title: string; kinds: FindingKind[]; tone?: string }[] = [
    { title: tr("当前异议"), kinds: ["objection"], tone: "attention" },
    { title: tr("可能需要你决定"), kinds: ["question"], tone: "attention" },
    { title: tr("此前的异议"), kinds: ["earlierObjection"] },
    { title: tr("成员提出的顾虑"), kinds: ["concern"] },
    { title: tr("成员的建议"), kinds: ["suggestion"] },
    { title: tr("成员列出的依据"), kinds: ["evidence"] },
    { title: tr("成立的前提"), kinds: ["condition"] },
    { title: tr("可能隐含的假设 · 待核实"), kinds: ["capacity", "forecast"] },
  ];
  return (
    <>
      <header className="analysis-summary" data-consensus={unanimous}>
        <div className="studio-capture">
          <h3>
            {unanimous ? (
              <CheckCircle2 size={19} />
            ) : objections ? (
              <CircleAlert size={19} />
            ) : (
              <MessagesSquare size={19} />
            )}
            {unanimous ? tr("已达成共识") : current ? tr("尚未达成共识") : tr("各自的观点")}
            {current && (
              <small>
                #{proposal} · {tr("{0}/{1} 人认可", count, members.length + missing)}
              </small>
            )}
          </h3>
          <button className="secondary" type="button" onClick={record}>
            <BookmarkPlus size={15} />
            {tr("记录决策")}
          </button>
        </div>
        {current ? (
          <button type="button" className="analysis-current" onClick={() => setOpened(current)}>
            <span>{current.text}</span>
            <ChevronRight size={15} />
          </button>
        ) : (
          <p>{tr("没有当前有效的统一方案。发言相似或任务完成都不代表已经认可。")}</p>
        )}
        <div className="analysis-people">
          {members.map((m) => (
            <button
              type="button"
              key={m.runId}
              aria-pressed={filter === m.runId}
              onClick={() => setFilter(filter === m.runId ? "" : m.runId)}
              title={tr("按成员筛选原话")}
            >
              <strong>{m.name}</strong>
              {m.model && <small>{m.model}</small>}
              {current && (
                <span data-vote={m.objected ? "object" : m.agreed ? "agree" : "pending"}>
                  {m.objected ? tr("有异议") : m.agreed ? tr("已认可") : tr("未表态")}
                </span>
              )}
            </button>
          ))}
          {missing > 0 && <small>{tr("另有 {0} 位成员未加入", missing)}</small>}
        </div>
      </header>
      {report.omitted && <p>{tr("讨论较长，已省略部分材料。完整记录可在任务详情中查看。")}</p>}
      <div className="analysis-groups">
        {groups.map(({ title, kinds, tone }) => {
          const items = findings.filter(
            (f) => kinds.includes(f.kind) && (!filter || sources[f.source]?.runId === filter),
          );
          if (!items.length) return null;
          return (
            <section key={title} data-tone={tone}>
              <h4>
                {title}
                <small>{items.length}</small>
              </h4>
              {items.slice(0, expanded === title ? items.length : 2).map((f) => {
                const s = sources[f.source];
                if (!s) return null;
                return (
                  <div className="analysis-point" key={`${f.kind}:${f.source}:${f.quote}`}>
                    {f.kind === "capacity" && (
                      <strong>{tr("这项估算是否依赖满额或全部成功？")}</strong>
                    )}
                    {f.kind === "forecast" && (
                      <strong>{tr("预测期内，样本和趋势还能保持一致吗？")}</strong>
                    )}
                    <button type="button" onClick={() => setOpened(s)}>
                      <span>{f.quote}</span>
                      <small>
                        {attribution(s)} <ChevronRight size={12} />
                      </small>
                    </button>
                    {f.kind === "earlierObjection" && s.proposal !== null && (
                      <button
                        type="button"
                        className="text-button"
                        onClick={() =>
                          setOpened(
                            sources.find((v) => v.kind === "proposal" && v.sequence === s.proposal),
                          )
                        }
                        disabled={
                          !sources.some((v) => v.kind === "proposal" && v.sequence === s.proposal)
                        }
                      >
                        {tr("对照方案 #{0}", s.proposal)}
                      </button>
                    )}
                  </div>
                );
              })}
              {items.length > 2 && (
                <button
                  className="text-button"
                  type="button"
                  onClick={() => setExpanded(expanded === title ? "" : title)}
                >
                  {expanded === title ? tr("收起") : tr("再查看 {0} 条", items.length - 2)}
                </button>
              )}
            </section>
          );
        })}
      </div>
      <details className="analysis-originals">
        <summary>
          {tr("查看公开原文")} · {sources.filter((s) => !filter || s.runId === filter).length}
        </summary>
        {sources
          .filter((s) => !filter || s.runId === filter)
          .map((s) => (
            <button type="button" key={`${s.kind}:${s.sequence}`} onClick={() => setOpened(s)}>
              <small>{attribution(s)}</small>
              <span>{s.text}</span>
            </button>
          ))}
      </details>
      {opened && (
        <Modal
          className="studio-source"
          title={tr("讨论原文")}
          onClose={() => setOpened(undefined)}
        >
          <div className="analysis-original">
            <small>{attribution(opened)}</small>
            <MarkdownBody text={opened.text} sources={opened.citations} runId={opened.runId} />
            {opened.kind === "proposal" && current && opened.sequence !== proposal && (
              <>
                <h4>
                  {tr("当前方案")} #{proposal}
                </h4>
                <MarkdownBody text={current.text} />
              </>
            )}
          </div>
        </Modal>
      )}
    </>
  );
}
