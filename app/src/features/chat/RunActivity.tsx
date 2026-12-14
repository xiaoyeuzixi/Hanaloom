import { invoke } from "@tauri-apps/api/core";
import { Check, ChevronRight, CircleAlert, Copy, ListChecks, Terminal } from "lucide-react";
import { useEffect, useState } from "react";
import type { ActivityRow } from "../../generated/contracts";
import { dateFormat, tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { errorMessage, native } from "../../state/useApplication";
import { failedToolStep } from "./toolReceipt";
import "./activity.css";

const time = dateFormat({
  hour12: false,
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});

function mergeRows(rows: ActivityRow[], incoming: ActivityRow[]) {
  const next = rows.slice();
  const calls = new Map(
    next.flatMap(({ step }, index) =>
      step.call && step.phase === "started" ? [[step.call, index] as const] : [],
    ),
  );
  for (const row of incoming) {
    const prior = calls.get(row.step.call);
    if (row.step.call && row.step.phase === "started") calls.set(row.step.call, next.length);
    if (prior === undefined || row.step.phase === "started") next.push(row);
    else {
      const start = next[prior];
      if (!start) continue;
      next[prior] = { ...start, step: { ...row.step, input: row.step.input || start.step.input } };
      calls.delete(row.step.call);
    }
  }
  return next;
}

function failed(row: ActivityRow) {
  return (
    row.step.phase === "failed" ||
    (row.step.phase === "note" && failedToolStep({ ...row, kind: "tool", detail: row.step.label }))
  );
}

function Step({
  row,
  active,
  expanded,
  toggle,
}: {
  row: ActivityRow;
  active: boolean;
  expanded: boolean;
  toggle: () => void;
}) {
  const { step, at } = row;
  const [copied, setCopied] = useState("");
  const pending = step.phase === "started";
  const hasDetail = !!(step.input || step.output);
  const label = step.label.split("；等待 Agent")[0] ?? step.label;
  const title =
    pending && !active
      ? tr("{0} · 未收到回执", nativeText(label.replace(/^正在/u, "")))
      : nativeText(label);
  const Icon = failed(row)
    ? CircleAlert
    : pending
      ? Terminal
      : step.phase === "note"
        ? ListChecks
        : Check;
  return (
    <li data-failed={failed(row)} data-pending={pending && active}>
      <button
        type="button"
        className="activity-item"
        disabled={!hasDetail}
        aria-expanded={hasDetail ? expanded : undefined}
        onClick={toggle}
      >
        <Icon size={14} />
        <span>
          <strong>{title}</strong>
          {!expanded && (step.input || (failed(row) && step.output)) && (
            <code>{step.input || step.output}</code>
          )}
        </span>
        <time dateTime={at}>{time.format(new Date(at))}</time>
        {hasDetail && <ChevronRight className="step-chevron" size={13} />}
      </button>
      {expanded && (
        <div className="activity-detail">
          <button
            className="activity-copy"
            type="button"
            aria-label={tr("复制本步内容")}
            onClick={() =>
              void navigator.clipboard
                .writeText([step.input, step.output].filter(Boolean).join("\n\n"))
                .then(
                  () => setCopied(tr("已复制")),
                  () => setCopied(tr("复制失败")),
                )
            }
          >
            <Copy size={12} />
            {copied || tr("复制")}
          </button>
          {step.input && <pre>{step.input}</pre>}
          {step.output && <pre>{step.output}</pre>}
        </div>
      )}
    </li>
  );
}

export function RunActivity({
  id,
  session,
  active,
  current,
  eager = false,
}: {
  id: string;
  session: string;
  active: boolean;
  current: string;
  eager?: boolean;
}) {
  const [rows, setRows] = useState<ActivityRow[]>([]);
  const [expanded, setExpanded] = useState(false);
  const [onlyFailures, setOnlyFailures] = useState(false);
  const [opened, setOpened] = useState<Set<number>>(() => new Set());
  const [error, setError] = useState("");
  const loaded = active || eager || expanded;
  useEffect(() => {
    if (!native || !loaded) return;
    let cursor = 0;
    let buffer: ActivityRow[] = [];
    const reads = watchChanges({
      subscribe: active ? chatChanges(session) : async () => () => {},
      read: async () => {
        let page: ActivityRow[];
        do {
          page = await invoke<ActivityRow[]>("run_activity", { runId: id, after: cursor });
          if (page.length) {
            buffer = mergeRows(buffer, page);
            cursor = page.at(-1)?.sequence ?? cursor;
          }
        } while (page.length === 64);
        return buffer;
      },
      update: (data) => {
        setRows(data);
        setError("");
        return active;
      },
      onError: (e) => setError(errorMessage(e)),
      delay: 110,
    });
    return () => reads.dispose();
  }, [id, session, active, loaded]);
  const failures = rows.filter(failed);
  if (!native || (loaded && !rows.length && !error && !active && eager)) return null;
  const visible = expanded
    ? onlyFailures && failures.length
      ? failures
      : rows
    : rows.filter((row, i) => opened.has(row.sequence) || (active && i >= rows.length - 3));
  return (
    <div className="run-activity" data-live={active}>
      <button
        type="button"
        className="activity-toggle"
        aria-expanded={expanded}
        onClick={() => {
          if (expanded) {
            setOpened(new Set());
            setOnlyFailures(false);
          }
          setExpanded(!expanded);
        }}
      >
        <ChevronRight size={14} className="step-chevron" />
        <span>{active ? nativeText(current) : tr("执行记录")}</span>
        {rows.length > 0 && (
          <small>
            {rows.length} {tr("条")}
          </small>
        )}
      </button>
      {expanded && failures.length > 0 && (
        <button
          type="button"
          className="activity-filter"
          aria-pressed={onlyFailures}
          onClick={() => setOnlyFailures(!onlyFailures)}
          title={tr("工具出错后 Agent 可以自行修正。任务结果以最终状态为准。")}
        >
          {onlyFailures ? tr("查看全部记录") : tr("只看未成功的调用 · {0}", failures.length)}
        </button>
      )}
      {error && <p role="alert">{error}</p>}
      {expanded && !rows.length && !active && !error && <p>{tr("这一轮没有工具记录。")}</p>}
      {!!visible.length && (
        <ol className="activity-list">
          {visible.map((row) => (
            <Step
              row={row}
              key={row.sequence}
              active={active}
              expanded={opened.has(row.sequence)}
              toggle={() =>
                setOpened((prior) => {
                  const next = new Set(prior);
                  if (next.has(row.sequence)) next.delete(row.sequence);
                  else next.add(row.sequence);
                  return next;
                })
              }
            />
          ))}
        </ol>
      )}
    </div>
  );
}
