import { listen } from "@tauri-apps/api/event";
import { Bell, BookmarkPlus, Check, MessageSquare, Pencil, Trash2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Modal } from "../../components/Modal";
import type { Decision, DecisionDraft, DecisionRule } from "../../generated/contracts";
import { currentLocale, tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { errorMessage } from "../../state/useApplication";
import { readStudio, type StudioWrite } from "./shared";

export function useDecisions(sessionId: string | undefined) {
  const [items, setItems] = useState<Decision[]>([]);
  const [reminders, setReminders] = useState<Record<string, number>>({});
  const [watching, setWatching] = useState(false);
  const [error, setError] = useState("");
  const request = useRef(0);
  const refresh = useCallback(() => {
    if (!sessionId) return;
    const current = ++request.current;
    readStudio(sessionId, { kind: "decisions", overview: true })
      .then((result) => {
        if (current !== request.current || result.kind !== "decisions") return;
        setItems(result.decisions);
        setReminders(result.reminders);
        setWatching(result.watching);
        setError("");
      })
      .catch((err) => {
        if (current === request.current) setError(errorMessage(err));
      });
  }, [sessionId]);
  useEffect(() => {
    setItems([]);
    setReminders({});
    setWatching(false);
    setError("");
    if (!sessionId) return;
    refresh();
    let timer: number | undefined;
    const events = ["studio-changed", "workspace-changed"].map((name) =>
      listen<string>(name, ({ payload }) => {
        if (name === "workspace-changed" && payload !== sessionId) return;
        window.clearTimeout(timer);
        timer = window.setTimeout(refresh, 180);
      }),
    );
    return () => {
      request.current++;
      window.clearTimeout(timer);
      for (const event of events) void event.then((off) => off()).catch(() => {});
    };
  }, [sessionId, refresh]);
  useEffect(() => {
    if (!watching) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) refresh();
    }, 30000);
    window.addEventListener("focus", refresh);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [watching, refresh]);
  return {
    items,
    reminders,
    error,
    refresh,
    count: items.filter((item) => item.state === "triggered").length,
  };
}

function ruleLabel(rule: DecisionRule) {
  switch (rule.kind) {
    case "date":
      return tr("到期时间 {0}", new Date(rule.at).toLocaleString(currentLocale()));
    case "present":
      return tr("出现文件 {0}", rule.path);
    case "changed":
      return tr("文件发生变化 {0}", rule.path);
    case "contains":
      return tr("{0} 含有「{1}」", rule.path, rule.text);
    default:
      return `${rule.path} · ${rule.pointer || "/"} ${rule.kind === "below" ? "<" : ">"} ${rule.threshold}`;
  }
}

function revisitMessage(d: Decision) {
  const value = d.currentValue !== null ? tr("当前数值为 {0}", d.currentValue) : "";
  return [
    tr("请重新评估这项决策。"),
    d.draft.choice,
    tr("当时的依据"),
    d.draft.reason,
    d.draft.alternative ? tr("未采用的方案") : "",
    d.draft.alternative,
    tr("复查条件"),
    ruleLabel(d.draft.rule),
    value,
  ]
    .filter(Boolean)
    .join("\n");
}

type Props = {
  memory: ReturnType<typeof useDecisions>;
  project: boolean;
  team: boolean;
  busy: boolean;
  write: StudioWrite;
  seed?: Partial<DecisionDraft>;
  originalRun?: string;
  inspect: (runId: string) => void;
  otherSessions: { id: string; title: string; count: number }[];
  jump: (id: string) => void;
  clearSeed: () => void;
};

export function Decisions({
  memory,
  project,
  team,
  busy,
  write,
  seed,
  clearSeed,
  originalRun,
  inspect,
  otherSessions,
  jump,
}: Props) {
  const [editing, setEditing] = useState<Decision | "new" | null>(seed ? "new" : null);
  const [review, setReview] = useState<{ item: Decision; text: string; requestId: string }>();
  const [remove, setRemove] = useState<Decision>();
  const labels = {
    watching: tr("关注中"),
    triggered: tr("需要复查"),
    acknowledged: tr("已知悉"),
    unavailable: tr("无法核对"),
  };
  const close = () => {
    setEditing(null);
    clearSeed();
  };
  return (
    <div className="studio-memory">
      <div className="studio-capture">
        <p>
          {seed && editing === "new"
            ? tr("以下是讨论摘录，可编辑。决策最多保留 500 个字符，保存前请核对。")
            : tr("只核对你设定的条件。是否让原会话继续，由你决定。")}
        </p>
        {!editing && (
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => setEditing("new")}
          >
            <BookmarkPlus size={15} />
            {tr("记录决策")}
          </button>
        )}
      </div>
      {memory.error && <p className="studio-error">{memory.error}</p>}
      {!editing && !!otherSessions.length && (
        <div className="studio-reminders">
          <small>{tr("其他会话需要复查")}</small>
          {otherSessions.map(({ id, title, count }) => (
            <button
              type="button"
              key={id}
              className="text-button"
              disabled={busy}
              onClick={() => jump(id)}
            >
              <Bell size={13} />
              {title} · {count}
            </button>
          ))}
        </div>
      )}
      {editing && (
        <DecisionForm
          key={editing === "new" ? "new" : editing.id}
          project={project}
          value={editing === "new" ? seed : editing.draft}
          busy={busy}
          close={close}
          save={async (draft) => {
            if (
              await write({
                kind: "remember",
                draft,
                id: editing === "new" ? null : editing.id,
                runId: editing === "new" ? (originalRun ?? null) : null,
              })
            )
              close();
          }}
        />
      )}
      {!editing && !memory.items.length && !otherSessions.length && (
        <div className="studio-empty">
          <span>
            <Bell size={26} strokeWidth={1.5} />
          </span>
          <h3>{tr("让当初的判断有迹可循")}</h3>
          <p>{tr("例如，决定暂时保留兼容层，并在旧版用户占比降到 3% 以下时提醒复查。")}</p>
        </div>
      )}
      {!editing &&
        memory.items.map((item) => (
          <article key={item.id}>
            <div className="studio-capture">
              <strong>{item.draft.choice}</strong>
              <span className="studio-flag" data-state={item.state}>
                {labels[item.state]}
              </span>
            </div>
            <div className="studio-memory-reasons">
              <div>
                <small>{tr("当时的依据")}</small>
                <p>{item.draft.reason}</p>
              </div>
              {!!item.draft.alternative && (
                <div>
                  <small>{tr("未采用的方案")}</small>
                  <p>{item.draft.alternative}</p>
                </div>
              )}
            </div>
            <div className="studio-condition">
              <Bell size={14} />
              <span>{ruleLabel(item.draft.rule)}</span>
              {item.currentValue !== null && (
                <strong>{tr("当前数值为 {0}", item.currentValue)}</strong>
              )}
            </div>
            {item.issue && <p className="studio-error">{nativeText(item.issue)}</p>}
            <div className="studio-actions">
              {team && item.originalRun && (
                <button
                  type="button"
                  className="text-button"
                  disabled={busy}
                  onClick={() => {
                    if (item.originalRun) inspect(item.originalRun);
                  }}
                >
                  {tr("查看当时的讨论")}
                </button>
              )}
              <button
                type="button"
                className="secondary"
                disabled={busy}
                onClick={() =>
                  setReview({ item, text: revisitMessage(item), requestId: crypto.randomUUID() })
                }
              >
                <MessageSquare size={14} />
                {team ? tr("请原团队复议") : tr("在原会话复议")}
              </button>
              {item.state === "triggered" && item.observation !== null && (
                <button
                  className="text-button"
                  type="button"
                  disabled={busy}
                  onClick={() => {
                    if (item.observation !== null)
                      void write({
                        kind: "acknowledge",
                        id: item.id,
                        observation: item.observation,
                      });
                  }}
                >
                  <Check size={14} />
                  {tr("维持原决定")}
                </button>
              )}
              <button
                type="button"
                className="text-button"
                disabled={busy}
                onClick={() => setEditing(item)}
              >
                <Pencil size={14} />
                {tr("编辑")}
              </button>
              <button
                type="button"
                className="icon-button"
                aria-label={tr("删除决策")}
                title={tr("删除决策")}
                disabled={busy}
                onClick={() => setRemove(item)}
              >
                <Trash2 size={14} />
              </button>
            </div>
          </article>
        ))}
      {review && (
        <Modal
          title={team ? tr("请原团队复议") : tr("在原会话复议")}
          icon={MessageSquare}
          className="studio-review"
          onClose={() => setReview(undefined)}
        >
          <div className="dialog-body">
            <p>{tr("发送后将沿用原会话的成员和模型，产生新的模型用量。")}</p>
            <textarea
              aria-label={tr("复议内容")}
              rows={10}
              value={review.text}
              maxLength={20000}
              onChange={(e) => setReview({ ...review, text: e.target.value })}
            />
          </div>
          <footer className="modal-actions">
            <button type="button" className="secondary" onClick={() => setReview(undefined)}>
              {tr("取消")}
            </button>
            <button
              type="button"
              className="primary"
              disabled={busy || !review.text.trim()}
              onClick={async () => {
                if (
                  await write({
                    kind: "revisit",
                    id: review.item.id,
                    text: review.text,
                    requestId: review.requestId,
                  })
                )
                  setReview(undefined);
              }}
            >
              {tr("确认发送")}
            </button>
          </footer>
        </Modal>
      )}
      {remove && (
        <Modal
          title={tr("删除决策")}
          icon={Trash2}
          tone="danger"
          onClose={() => setRemove(undefined)}
        >
          <div className="dialog-body">
            <p>{tr("只删除这条决策及提醒，保留原会话和项目。")}</p>
            <strong>{remove.draft.choice}</strong>
          </div>
          <footer className="modal-actions">
            <button type="button" className="secondary" onClick={() => setRemove(undefined)}>
              {tr("取消")}
            </button>
            <button
              type="button"
              disabled={busy}
              className="primary destructive"
              onClick={async () => {
                if (await write({ kind: "forget", id: remove.id })) setRemove(undefined);
              }}
            >
              {tr("删除决策")}
            </button>
          </footer>
        </Modal>
      )}
    </div>
  );
}

function localDate(date: Date) {
  return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}

function DecisionForm({
  value,
  project,
  busy,
  close,
  save,
}: {
  value?: Partial<DecisionDraft>;
  project: boolean;
  busy: boolean;
  close: () => void;
  save: (d: DecisionDraft) => Promise<void>;
}) {
  const [choice, setChoice] = useState(value?.choice ?? "");
  const [reason, setReason] = useState(value?.reason ?? "");
  const [alternative, setAlternative] = useState(value?.alternative ?? "");
  const rule = value?.rule;
  const [kind, setKind] = useState<DecisionRule["kind"]>(
    rule?.kind ?? (project ? "changed" : "date"),
  );
  const [path, setPath] = useState(rule && "path" in rule ? rule.path : "");
  const [text, setText] = useState(rule && "text" in rule ? rule.text : "");
  const [pointer, setPointer] = useState(rule && "pointer" in rule ? rule.pointer : "");
  const [threshold, setThreshold] = useState(
    rule && "threshold" in rule ? String(rule.threshold) : "",
  );
  const [date, setDate] = useState(rule?.kind === "date" ? localDate(new Date(rule.at)) : "");
  return (
    <form
      className="studio-decision-form"
      onSubmit={(event) => {
        event.preventDefault();
        const condition: DecisionRule =
          kind === "date"
            ? { kind, at: new Date(date).toISOString() }
            : kind === "changed" || kind === "present"
              ? { kind, path }
              : kind === "contains"
                ? { kind, path, text }
                : { kind, path, pointer, threshold: Number(threshold) };
        void save({ choice, reason, alternative, rule: condition });
      }}
    >
      <label>
        {tr("作出的决定")}
        <textarea
          rows={3}
          required
          maxLength={500}
          value={choice}
          onChange={(e) => setChoice(e.target.value)}
        />
      </label>
      <div className="studio-memory-reasons">
        <label>
          {tr("当时的依据")}
          <textarea
            rows={4}
            required
            maxLength={6000}
            value={reason}
            onChange={(e) => setReason(e.target.value)}
          />
        </label>
        <label>
          {tr("未采用的方案")}
          <textarea
            rows={4}
            maxLength={6000}
            value={alternative}
            onChange={(e) => setAlternative(e.target.value)}
          />
        </label>
      </div>
      <label>
        {tr("复查条件")}
        <select value={kind} onChange={(e) => setKind(e.target.value as DecisionRule["kind"])}>
          {project && (
            <>
              <option value="changed">{tr("指定文件有变化")}</option>
              <option value="present">{tr("指定文件已出现")}</option>
              <option value="contains">{tr("文件包含指定文字")}</option>
              <option value="below">{tr("JSON 数值低于阈值")}</option>
              <option value="above">{tr("JSON 数值高于阈值")}</option>
            </>
          )}
          <option value="date">{tr("到达指定时间")}</option>
        </select>
      </label>
      {kind === "date" ? (
        <input
          type="datetime-local"
          required
          aria-label={tr("复查时间")}
          value={date}
          onChange={(e) => setDate(e.target.value)}
        />
      ) : (
        <input
          required
          aria-label={tr("项目相对路径")}
          placeholder={tr("项目相对路径，例如 data/metrics.json")}
          value={path}
          onChange={(e) => setPath(e.target.value)}
        />
      )}
      {kind === "contains" && (
        <input
          required
          aria-label={tr("指定文字")}
          placeholder={tr("指定文字")}
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
      )}
      {(kind === "below" || kind === "above") && (
        <div className="studio-memory-reasons">
          <input
            placeholder={tr("JSON 路径，例如 /usage/legacy")}
            aria-label={tr("JSON 路径")}
            value={pointer}
            onChange={(e) => setPointer(e.target.value)}
          />
          <input
            type="number"
            step="any"
            required
            aria-label={tr("阈值")}
            placeholder={tr("阈值")}
            value={threshold}
            onChange={(e) => setThreshold(e.target.value)}
          />
        </div>
      )}
      <div className="studio-actions">
        <button type="button" className="secondary" disabled={busy} onClick={close}>
          {tr("取消")}
        </button>
        <button
          type="submit"
          className="primary"
          disabled={busy || !choice.trim() || !reason.trim()}
        >
          {tr("保存决策")}
        </button>
      </div>
    </form>
  );
}
