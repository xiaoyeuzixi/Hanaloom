import {
  ArrowRight,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  Clock3,
  FileText,
  MessageSquareText,
  MessagesSquare,
  PencilLine,
  UserRound,
  UsersRound,
} from "lucide-react";
import { useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import { MarkdownBody } from "../../components/MarkdownBody";
import { Modal } from "../../components/Modal";
import type { TeamPlan } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import type { discussionProgress } from "../team/taskModes";
import "./discussion-review.css";

type Progress = ReturnType<typeof discussionProgress>;

function Objection({ text }: { text: string }) {
  const [expanded, setExpanded] = useState(false);
  const long = text.length > 105 || text.split("\n", 4).length > 3;
  return (
    <div className="review-objection">
      <p data-preview={long && !expanded}>{text}</p>
      {long && (
        <button
          type="button"
          className="text-button"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? tr("收起意见") : tr("展开全文")}
          <ChevronRight size={14} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

function Opinions({ plan, progress }: { plan: TeamPlan; progress: Progress }) {
  const runs = new Map(progress.runs.map((run) => [run.id, run]));
  // 保留同一状态下的名单顺序，优先展示仍需解决的问题。
  const members = [...plan.members].sort((a, b) => Number(!!b.objection) - Number(!!a.objection));
  const list = (
    <ul className="review-members" aria-label={tr("成员意见")}>
      {members.map(({ runId, name, objection, agreed, read }) => {
        const run = runs.get(runId);
        const Icon = objection ? CircleAlert : agreed ? CircleCheck : Clock3;
        const status = objection
          ? tr("有异议")
          : agreed
            ? tr("已认可")
            : run?.reviewPause
              ? tr("已暂停")
              : run?.status === "failed" || run?.status === "interrupted"
                ? tr("运行异常")
                : run?.status === "cancelled"
                  ? tr("已停止")
                  : run?.status !== "running"
                    ? tr("未表态")
                    : !plan.text
                      ? tr("讨论中")
                      : read
                        ? tr("已读，待表态")
                        : tr("待阅读");
        return (
          <li
            className="review-member"
            key={runId}
            data-position={objection ? "object" : agreed ? "agree" : "waiting"}
          >
            <span className="review-avatar">
              {run ? <AgentIcon runtime={run.member.runtime} size={18} /> : <UserRound size={16} />}
            </span>
            <span className="review-name">{name}</span>
            <span className="review-choice">
              <Icon size={15} aria-hidden="true" />
              {status}
            </span>
            {objection && <Objection text={objection} />}
          </li>
        );
      })}
    </ul>
  );
  if (!plan.unanimous) return list;
  return (
    <details className="review-signatures">
      <summary>
        <UsersRound size={16} aria-hidden="true" />
        <span>{tr("成员意见")}</span>
        <span className="review-names">{members.map((member) => member.name).join(tr("、"))}</span>
        <ChevronRight size={15} aria-hidden="true" />
      </summary>
      {list}
    </details>
  );
}

function Feedback({ text }: { text: string }) {
  const heading = (
    <>
      <MessageSquareText size={15} aria-hidden="true" />
      {tr("你的补充")}
    </>
  );
  if (text.length > 96 || text.split("\n", 4).length > 3) {
    return (
      <details className="review-feedback review-full-note">
        <summary className="review-label">
          {heading}
          <span>{text}</span>
          <ChevronRight size={15} aria-hidden="true" />
        </summary>
        <p>{text}</p>
      </details>
    );
  }
  return (
    <section className="review-feedback">
      <h3 className="review-label">{heading}</h3>
      <p>{text}</p>
    </section>
  );
}

export function DiscussionBar({
  progress,
  plan,
  project,
  production,
  sending,
  saving,
  disabled,
  inspect,
  adjust,
  confirm,
  comment,
}: {
  progress: Progress;
  plan?: TeamPlan;
  project?: string;
  production?: { count: number };
  sending: boolean;
  saving: boolean;
  disabled: boolean;
  inspect: () => void;
  adjust: () => void;
  confirm: () => void;
  comment: () => void;
}) {
  const [open, setOpen] = useState(false);
  const { total, completed, active, finished } = progress;
  const agreed = plan?.members.filter((m) => m.agreed).length ?? 0;
  const objections = plan?.members.filter((m) => m.objection).length ?? 0;
  const pending = plan?.members.filter((m) => !m.agreed && !m.objection) ?? [];
  const count = tr("{0}/{1} 人认可", agreed, total);
  const ready = !!production && !!plan?.unanimous && !plan.advisory;
  const agreedAdvice = !!plan?.advisory && plan.unanimous;
  const pause =
    !ready && !agreedAdvice && progress.runs.find((run) => run.reviewPause)?.reviewPause;
  const absent = plan?.members.find((m) => {
    const run = progress.runs.find((r) => r.id === m.runId);
    return (
      run?.status === "failed" ||
      run?.status === "interrupted" ||
      (run?.status === "completed" && !m.agreed && !m.objection)
    );
  });
  const waiting = !pause && !!active.length && absent;
  const attention =
    !!pause || !!waiting || !!objections || (!active.length && !sending && !ready && !agreedAdvice);
  const title = sending
    ? tr("正在发送意见…")
    : pause
      ? active.length
        ? tr("正在暂停讨论")
        : tr("讨论已暂停")
      : waiting
        ? tr("等待{0}重新加入", waiting.name)
        : ready
          ? tr("全员认可，等待你确认")
          : agreedAdvice
            ? tr("全员已认可推荐方案")
            : objections
              ? tr("{0} 人有异议", objections)
              : plan?.unanimous && active.length
                ? tr("全员认可，正在整理结论")
                : !active.length && !finished
                  ? tr("讨论未完成")
                  : !active.length
                    ? tr("尚未达成共识")
                    : plan?.text
                      ? pending.length === 1 && pending[0]
                        ? tr("等待{0}确认方案", pending[0].name)
                        : tr("正在审阅方案")
                      : plan?.feedback
                        ? tr("正在根据你的意见修改")
                        : plan
                          ? plan.advisory
                            ? tr("正在比较方案")
                            : tr("正在商定执行方案")
                          : tr("正在讨论");
  const projectInfo = production && (
    <>
      {production.count} {tr("人 ·")}{" "}
      <span className="discussion-destination" title={project}>
        {project ? tr("「{0}」", project) : tr("自动新建项目")}
      </span>{" "}
      {tr("· 可修改项目文件")}
    </>
  );
  const confirmButton = ready && (
    <button
      className="primary task-produce"
      type="button"
      disabled={disabled}
      title={tr("点击后立即启动制作，无需再次确认")}
      onClick={confirm}
    >
      {saving ? tr("正在启动制作…") : tr("确认方案并制作")}
      <ArrowRight size={16} aria-hidden="true" />
    </button>
  );
  if (!plan && finished && !sending) return null;
  return (
    <>
      {ready ? (
        <section className="discussion-ready" aria-label={tr("制作确认")}>
          <div className="discussion-summary">
            <strong role="status">
              <CircleCheck size={17} aria-hidden="true" />
              {title}
            </strong>
            <small>{projectInfo}</small>
          </div>
          <div className="discussion-actions">
            <button
              type="button"
              className="text-button"
              aria-haspopup="dialog"
              onClick={() => setOpen(true)}
            >
              {tr("查看方案")}
            </button>
            <button type="button" className="text-button" disabled={disabled} onClick={adjust}>
              {tr("成员与权限")}
            </button>
            {confirmButton}
          </div>
        </section>
      ) : (
        (!plan?.unanimous || active.length > 0 || !finished || sending) && (
          <button
            className={`discussion-progress${attention ? " incomplete" : ""}${pause ? " paused" : ""}`}
            type="button"
            onClick={() => (plan ? setOpen(true) : inspect())}
            aria-haspopup="dialog"
          >
            {attention ? <CircleAlert size={16} /> : <MessagesSquare size={16} />}
            <span role="status">
              {title}
              {pause && <span className="discussion-cause">{pause}</span>}
              {!sending && (
                <span className="discussion-count">
                  {" "}
                  · {plan?.text && `#${plan.id} · `}
                  {plan ? count : tr("{0}/{1} 人已完成", completed, total)}
                </span>
              )}
              {!!active.length && !pause && !sending && !plan?.unanimous && (
                <span className="discussion-count">
                  {" "}
                  · {active.length} {tr("人讨论中")}
                </span>
              )}
            </span>
            <ChevronRight size={14} aria-hidden="true" />
          </button>
        )
      )}
      {open && plan && (
        <Modal
          title={tr("方案与成员意见")}
          className="discussion-review"
          onClose={() => setOpen(false)}
        >
          <div
            className="review-progress"
            role="status"
            data-attention={attention}
            data-ready={ready}
            data-paused={!!pause}
          >
            <span className="review-state">
              {attention ? (
                <CircleAlert size={17} />
              ) : plan.unanimous ? (
                <CircleCheck size={17} />
              ) : (
                <MessagesSquare size={17} />
              )}
              {title}
            </span>
            <span className="review-count">
              <strong>{agreed}</strong> / {total} {tr("人认可")}
            </span>
            <div className="review-track" aria-hidden="true">
              {Array.from({ length: total }, (_, index) => (
                <span
                  key={plan.members[index]?.runId ?? `missing-${index}`}
                  data-filled={index < agreed}
                />
              ))}
            </div>
          </div>
          <div className="review-scroll" key={plan.id}>
            {pause && (
              <p className="review-pause" role="alert">
                {pause} {plan.text ? tr("已保留当前方案和发言。") : tr("已保留讨论记录。")}
              </p>
            )}
            {plan.feedback && <Feedback text={plan.feedback} />}
            <Opinions plan={plan} progress={progress} />
            {plan.text && (
              <section className="review-proposal">
                <h3 className="review-label">
                  <FileText size={15} />
                  {plan.advisory ? tr("推荐方案") : tr("执行方案")} #{plan.id}
                </h3>
                <MarkdownBody text={plan.text} />
              </section>
            )}
          </div>
          <footer className="review-actions">
            <p className="review-note">
              {projectInfo ??
                (attention && !active.length
                  ? tr("补充意见，让原团队继续讨论。")
                  : plan.advisory
                    ? tr("全员认可同一版方案后直接交付，无需确认。")
                    : tr("全员认可后，由你确认制作。"))}
            </p>
            <button
              type="button"
              className="text-button"
              onClick={() => {
                setOpen(false);
                window.dispatchEvent(
                  new CustomEvent("studio-analysis", { detail: progress.runs[0]?.sessionId }),
                );
              }}
            >
              <MessagesSquare size={15} />
              {tr("分歧分析")}
            </button>
            <button
              type="button"
              className={ready ? "secondary" : "primary"}
              disabled={sending || saving || (!!pause && !!active.length)}
              onClick={() => {
                setOpen(false);
                requestAnimationFrame(comment);
              }}
            >
              <PencilLine size={16} aria-hidden="true" />
              {tr("补充意见")}
            </button>
            {confirmButton}
          </footer>
        </Modal>
      )}
    </>
  );
}
