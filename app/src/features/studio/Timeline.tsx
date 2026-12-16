import {
  ChevronLeft,
  ChevronRight,
  GitBranch,
  History,
  Pause,
  Play,
  RotateCcw,
  Save,
} from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type {
  StudioEvent,
  StudioRun,
  StudioTracking,
  StudioVersion,
} from "../../generated/contracts";
import { currentLocale, tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { errorMessage } from "../../state/useApplication";
import { isSnapshot, readStudio, type StudioWrite, versionMeta, versionName } from "./shared";

type Props = {
  sessionId: string;
  versions: StudioVersion[];
  busy: boolean;
  write: StudioWrite;
  compare: (v: StudioVersion, current?: boolean) => void;
};

export function Timeline({ sessionId, versions, busy, write, compare }: Props) {
  const [runs, setRuns] = useState<StudioRun[]>([]);
  const [tracking, setTracking] = useState<StudioTracking>();
  const [next, setNext] = useState<number | null>(null);
  const [title, setTitle] = useState("");
  const [fork, setFork] = useState("");
  const [forkName, setForkName] = useState("");
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<StudioRun>();
  const [page, setPage] = useState<{ before: number | null; versions: StudioVersion[] }>({
    before: null,
    versions,
  });
  const reload = useCallback(() => setPage({ before: null, versions }), [versions]);
  useEffect(() => {
    let active = true;
    let timer: number | undefined;
    const before = page.versions === versions ? page.before : null;
    readStudio(sessionId, { kind: "history", before })
      .then((data) => {
        if (!active || data.kind !== "history") return;
        setTracking(data.tracking);
        setError("");
        setRuns((list) => (before === null ? data.runs : [...list, ...data.runs]));
        setNext(data.next);
        if (data.runs.some((run) => run.status === "running" || run.status === "cancelling"))
          timer = window.setTimeout(reload, 3000);
      })
      .catch((e) => {
        if (active) setError(errorMessage(e));
      });
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [sessionId, page, reload, versions]);
  const nodes = versions.filter(isSnapshot);
  return (
    <div className="studio-timeline">
      <div className="studio-capture">
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (await write({ kind: "checkpoint", title, automatic: null })) setTitle("");
          }}
        >
          <input
            aria-label={tr("节点名称")}
            placeholder={tr("节点名称，例如「改版前」")}
            required
            maxLength={120}
            value={title}
            onChange={(e) => setTitle(e.target.value)}
          />
          <button type="submit" className="primary" disabled={busy || !title.trim()}>
            <Save size={15} />
            {tr("保存节点")}
          </button>
        </form>
        <label>
          <input
            type="checkbox"
            checked={tracking?.enabled ?? false}
            disabled={busy || !tracking}
            onChange={async (e) => {
              const enabled = e.target.checked;
              if (await write({ kind: "track", enabled })) setTracking({ enabled, error: null });
            }}
          />
          {tr("项目空闲时自动保存新改动")}
        </label>
      </div>
      <p>
        {tr("节点记录项目文件，已保存的内容在本机去重。执行记录可以直接回放，不会再次调用模型。")}
      </p>
      {(error || tracking?.error) && (
        <p role="alert" className="studio-error">
          {error || nativeText(tracking?.error ?? "")}
        </p>
      )}
      <div className="studio-timeline-grid">
        <section>
          <h3>{tr("项目节点")}</h3>
          {!nodes.length && <p>{tr("还没有文件快照。先保存一个节点，即可从这里分叉或还原。")}</p>}
          {nodes.map((v) => (
            <article key={v.id} className="studio-node">
              <strong>{versionName(v)}</strong>
              <small>{versionMeta(v)}</small>
              <div className="studio-actions">
                <button
                  type="button"
                  className="text-button"
                  disabled={busy}
                  onClick={() => compare(v)}
                >
                  {tr("版本对比")}
                </button>
                <button
                  type="button"
                  className="text-button"
                  disabled={busy}
                  onClick={() => {
                    setFork(fork === v.id ? "" : v.id);
                    setForkName(tr("{0} · 分叉", versionName(v)).slice(0, 120));
                  }}
                >
                  <GitBranch size={13} />
                  {tr("分叉")}
                </button>
                <button
                  type="button"
                  className="text-button"
                  disabled={busy}
                  onClick={() => compare(v, true)}
                >
                  <RotateCcw size={13} />
                  {tr("局部还原")}
                </button>
              </div>
              {fork === v.id && (
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    void write({ kind: "fork", title: forkName, source: v.id });
                  }}
                >
                  <input
                    maxLength={120}
                    required
                    value={forkName}
                    aria-label={tr("新版本名称")}
                    onChange={(e) => setForkName(e.target.value)}
                  />
                  <button className="secondary" type="submit" disabled={busy || !forkName.trim()}>
                    {tr("创建独立副本")}
                  </button>
                </form>
              )}
            </article>
          ))}
        </section>
        <section>
          <h3>{tr("会话执行记录")}</h3>
          {!runs.length && <p>{tr("这条会话还没有项目执行记录。")}</p>}
          {selected ? (
            <Replay run={selected} sessionId={sessionId} close={() => setSelected(undefined)} />
          ) : (
            <>
              {runs.map((r) => (
                <button
                  type="button"
                  key={r.runId}
                  className="studio-run"
                  onClick={() => setSelected(r)}
                >
                  <History size={16} />
                  <div>
                    <strong>{r.title}</strong>
                    <small>
                      {[
                        r.model,
                        r.tokens !== null ? `${r.tokens.toLocaleString()} tokens` : "",
                        r.elapsedMs !== null ? `${(r.elapsedMs / 1000).toFixed(1)} s` : "",
                        r.at ? new Date(r.at).toLocaleString(currentLocale()) : "",
                        r.partial ? tr("部分统计") : "",
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </small>
                  </div>
                  <ChevronRight size={16} />
                </button>
              ))}
              {next !== null && (
                <button
                  type="button"
                  className="text-button"
                  onClick={() => setPage({ before: next, versions })}
                >
                  {tr("更早的执行记录")}
                </button>
              )}
            </>
          )}
        </section>
      </div>
    </div>
  );
}

function Replay({
  sessionId,
  run,
  close,
}: {
  sessionId: string;
  run: StudioRun;
  close: () => void;
}) {
  const [events, setEvents] = useState<StudioEvent[]>([]);
  const [position, setPosition] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [after, setAfter] = useState<number | null>(null);
  const [next, setNext] = useState<number | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    readStudio(sessionId, { kind: "replay", runId: run.runId, after })
      .then((result) => {
        if (!active || result.kind !== "replay") return;
        setEvents((list) => (after === null ? result.events : [...list, ...result.events]));
        setNext(result.next);
      })
      .catch((err) => {
        if (active) setError(errorMessage(err));
      });
    return () => {
      active = false;
    };
  }, [sessionId, run.runId, after]);
  useEffect(() => {
    if (!playing) return;
    if (position + 1 >= events.length) {
      if (next !== null) {
        setAfter(next);
        return;
      }
      setPlaying(false);
      return;
    }
    const timer = window.setTimeout(() => setPosition(position + 1), 1100);
    return () => window.clearTimeout(timer);
  }, [playing, position, events.length, next]);
  const current = events[position];
  return (
    <div className="studio-replay">
      <button type="button" className="text-button" onClick={close}>
        <ChevronLeft size={14} />
        {tr("返回执行记录")}
      </button>
      <strong>{run.title}</strong>
      {error && <p className="studio-error">{error}</p>}
      {!current && !error && <p>{tr("此处没有可回放的公开事件。")}</p>}
      {current && (
        <>
          <div className="studio-transport">
            <button
              className="icon-button"
              type="button"
              aria-label={playing ? tr("暂停回放") : tr("播放记录")}
              onClick={() => {
                if (!playing && position === events.length - 1 && next === null) setPosition(0);
                setPlaying(!playing);
              }}
            >
              {playing ? <Pause size={16} /> : <Play size={16} />}
            </button>
            <input
              type="range"
              min={0}
              max={Math.max(0, events.length - 1)}
              aria-label={tr("回放进度")}
              value={position}
              onChange={(e) => {
                setPlaying(false);
                setPosition(Number(e.target.value));
              }}
            />
            <small>
              {position + 1} / {events.length}
              {next !== null ? "+" : ""}
            </small>
          </div>
          <div className="studio-event">
            <small>
              {current.member} · {new Date(current.at).toLocaleTimeString(currentLocale())}
            </small>
            <p>{current.detail}</p>
          </div>
          <div className="studio-event-list">
            {events.map((event, index) => (
              <button
                type="button"
                key={event.sequence}
                aria-current={index === position}
                onClick={() => {
                  setPlaying(false);
                  setPosition(index);
                }}
              >
                <span>{index + 1}</span>
                <span>{event.detail}</span>
              </button>
            ))}
            {next !== null && (
              <button type="button" className="text-button" onClick={() => setAfter(next)}>
                {tr("载入后续事件")}
              </button>
            )}
          </div>
        </>
      )}
      {!!run.paths.length && (
        <small>
          {tr("涉及文件")} · {run.paths.join("、")}
        </small>
      )}
    </div>
  );
}
