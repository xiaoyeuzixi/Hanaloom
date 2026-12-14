import { invoke } from "@tauri-apps/api/core";
import {
  BookOpenCheck,
  Check,
  ChevronRight,
  CircleAlert,
  Copy,
  FileText,
  Lightbulb,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import { MarkdownBody } from "../../components/MarkdownBody";
import { Modal } from "../../components/Modal";
import type { ChatStatus, TaskResults, TeamPlan, WorkTask } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { errorMessage } from "../../state/useApplication";
import { ChatHistory } from "./ChatHistory";
import { MemberDetails, runStatus } from "./MemberDetails";
import { TeamDiscussion } from "./TeamDiscussion";
import "./task-details.css";

type Participant = {
  runId: string;
  memberId: string;
  name: string;
  runtime: string;
  status: ChatStatus;
  message: string;
  wakeCount?: number;
};
type Props = {
  task: WorkTask;
  root: string;
  members: Participant[];
  compact?: boolean;
  plan?: TeamPlan;
};

function CopyText({ text }: { text: string }) {
  const [state, set] = useState<"copied" | "failed" | "">("");
  useEffect(() => {
    if (!state) return;
    const timer = setTimeout(() => set(""), 1800);
    return () => clearTimeout(timer);
  }, [state]);
  return (
    <button
      type="button"
      className="result-copy"
      onClick={() =>
        navigator.clipboard.writeText(text).then(
          () => set("copied"),
          () => set("failed"),
        )
      }
    >
      {state === "copied" ? <Check size={13} /> : <Copy size={13} />}
      {state === "copied" ? tr("已复制") : state === "failed" ? tr("请手动复制") : tr("复制")}
    </button>
  );
}

function Results({ task, root, members, active, plan: currentPlan }: Props & { active: boolean }) {
  const [result, setResult] = useState<TaskResults>();
  const [error, setError] = useState("");
  // 主会话已订阅进度。仅在成员交付或被重新唤醒时取正文，避免每次工具输出都重读全组。
  const delivered = members
    .filter((m) => m.status === "completed")
    .map((m) => `${m.runId}/${m.wakeCount ?? 0}`)
    .join(",");
  const readKey = currentPlan?.text ? undefined : delivered || (active ? undefined : "finished");
  useEffect(() => {
    if (!readKey) return;
    let current = true;
    const timer = window.setTimeout(
      () => {
        void invoke<TaskResults>("task_results", { sessionId: task.sessionId, root }).then(
          (data) => {
            if (!current) return;
            setResult(data);
            setError("");
          },
          (e) => {
            if (current) setError(errorMessage(e));
          },
        );
      },
      active ? 160 : 0,
    );
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [task.sessionId, root, readKey, active]);
  const plan = currentPlan ?? result?.plan;
  const byRun = new Map(result?.replies.map((r) => [r.runId, r]));
  const ready = members.filter((m) => m.status === "completed" && byRun.has(m.runId));
  const host = ready.find((m) => m.memberId === task.hostId);
  // 共同方案只展示一份。头脑风暴保留不同方向，其他模式优先呈现主持人汇总。
  const answers = plan ? [] : host && task.mode !== "brainstorm" && !active ? [host] : ready;
  const incomplete = members.filter((m) =>
    ["failed", "interrupted", "cancelled", "paused"].includes(m.status),
  );
  return (
    <div className="task-results" data-ready={!!plan?.text || answers.length > 0}>
      {error && !plan?.text && <p role="alert">{error}</p>}
      {incomplete.length > 0 && (
        <div className="result-incomplete">
          {incomplete.map((m) => (
            <p key={m.runId}>
              {m.name} · {runStatus[m.status]}　{nativeText(m.message)}
            </p>
          ))}
        </div>
      )}
      {plan?.text ? (
        <section className="result-plan">
          <header>
            <strong>
              {plan.unanimous
                ? plan.advisory
                  ? tr("全员认可的推荐方案")
                  : tr("全员认可的执行方案")
                : active
                  ? tr("正在复核的方案")
                  : tr("尚未达成共识的方案")}
              {` · #${plan.id}`}
            </strong>
            <CopyText text={plan.text} />
          </header>
          <MarkdownBody text={plan.text} />
        </section>
      ) : (
        <>
          {plan && !active && <p className="result-note">{tr("尚未形成共同方案。")}</p>}
          {answers.map((m) => {
            const reply = byRun.get(m.runId);
            return (
              reply && (
                <article key={reply.sequence} className="result-answer">
                  <header>
                    <strong>{m.name}</strong>
                    <CopyText text={reply.text} />
                  </header>
                  <MarkdownBody
                    text={reply.text}
                    runId={reply.runId}
                    sources={reply.citations}
                    paragraphRefs={reply.paragraphRefs}
                  />
                </article>
              )
            );
          })}
          {!active && result && !plan && !answers.length && !incomplete.length && (
            <p className="result-note">{tr("成员未留下最终回复。")}</p>
          )}
        </>
      )}
    </div>
  );
}

/** 结果直接放在对话里。打开详情才订阅群聊，单人任务一步进入运行记录。 */
export function TaskDetails({ task, root, members, compact, plan }: Props) {
  const [open, setOpen] = useState(false);
  const [selected, select] = useState<Participant>();
  const active = members.some((m) => m.status === "running" || m.status === "cancelling");
  const follow = useRef(active);
  const done = members.filter((m) => m.status === "completed").length;
  const failed = members.filter((m) => m.status === "failed" || m.status === "interrupted").length;
  const Icon = failed
    ? CircleAlert
    : task.mode === "brainstorm"
      ? Lightbulb
      : task.mode === "discussPlan"
        ? BookOpenCheck
        : FileText;
  const stage = active
    ? task.mode === "brainstorm"
      ? tr("正在独立构思")
      : task.mode === "discussPlan"
        ? tr("正在比较方案")
        : tr("进行中")
    : plan && !plan.unanimous
      ? tr("尚未达成共识")
      : done === members.length
        ? tr("已完成")
        : tr("未全部完成");
  return (
    <section className="task-output" aria-label={tr("任务结果")}>
      <header className="task-overview" data-error={!!failed}>
        <Icon size={16} aria-hidden="true" />
        <strong>
          {task.mode === "brainstorm"
            ? tr("创意集")
            : task.mode === "discussPlan" || task.mode === "discussThenBuild"
              ? tr("讨论结果")
              : tr("任务结果")}
        </strong>
        <small role="status">
          {stage}
          {members.length > 1 && tr(" · {0}/{1} 人", done, members.length)}
          {failed > 0 && tr(" · {0} 人异常", failed)}
        </small>
        <button
          type="button"
          aria-haspopup="dialog"
          onClick={() => {
            if (task.mode === "single") return select(members[0]);
            follow.current = active;
            setOpen(true);
          }}
        >
          {tr("查看详情")} <ChevronRight size={15} />
        </button>
      </header>
      {!compact && (
        <Results task={task} root={root} members={members} active={active} plan={plan} />
      )}
      {open && (
        <Modal
          title={task.mode === "brainstorm" ? tr("独立构思记录") : tr("协作过程")}
          className="task-detail"
          onClose={() => setOpen(false)}
        >
          <div className="result-people">
            {members.map((m) => (
              <button key={m.runId} type="button" onClick={() => select(m)}>
                <AgentIcon runtime={m.runtime} size={15} />
                {m.name}
                <small>{runStatus[m.status]}</small>
                <ChevronRight size={13} />
              </button>
            ))}
          </div>
          <ChatHistory follow={follow}>
            <TeamDiscussion
              root={root}
              session={task.sessionId}
              active={active}
              independent={task.mode === "brainstorm"}
            />
          </ChatHistory>
        </Modal>
      )}
      {selected && (
        <MemberDetails
          sessionId={task.sessionId}
          member={{ id: selected.memberId, runtime: selected.runtime }}
          initialRun={selected.runId}
          close={() => select(undefined)}
        />
      )}
    </section>
  );
}
