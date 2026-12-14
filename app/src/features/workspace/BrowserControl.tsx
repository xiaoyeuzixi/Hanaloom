import { invoke } from "@tauri-apps/api/core";
import { CircleStop, Globe } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import type { BrowserControlCommand } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { useControlState } from "./useControlState";

export function useBrowserControl(session: string, enabled: boolean) {
  const { state: value, error, execute } = useControlState("browser_control", session, enabled);
  const run = useCallback(
    (action: BrowserControlCommand) =>
      execute(() => invoke("browser_control", { sessionId: session, action })),
    [session, execute],
  );
  return {
    target: value?.target,
    taskPages: value?.taskPages ?? [],
    sessionId: value?.sessionId ?? session,
    error,
    run,
  };
}

export function BrowserControls({
  control,
  showPage,
  inside = false,
}: {
  control: ReturnType<typeof useBrowserControl>;
  showPage?: () => void;
  inside?: boolean;
}) {
  const { target, taskPages, error, run } = control;
  if (!inside && taskPages.length > 0 && showPage) {
    return (
      <button className="text-button browser-target-name" type="button" onClick={showPage}>
        <Globe size={14} aria-hidden="true" />
        <span>
          {taskPages.length} {tr("个采集网页")}
        </span>
      </button>
    );
  }
  if (!target || (target.kind === "builtin" && (inside || !target.revision))) return null;
  const label = target.connecting
    ? tr("等待 {0} 确认", target.title)
    : target.connected
      ? target.title || tr("网页")
      : tr("{0} · 已断开", target.title || tr("网页"));
  return (
    <div className="browser-target-bar">
      {target.kind === "builtin" && showPage ? (
        <button
          className="text-button browser-target-name"
          type="button"
          title={label}
          onClick={showPage}
        >
          <Globe size={13} aria-hidden="true" />
          <span>{label}</span>
        </button>
      ) : (
        <div className="browser-target-name" title={label}>
          <Globe size={13} aria-hidden="true" />
          <span>{label}</span>
        </div>
      )}
      {target.member && (
        <span className="browser-target-owner" title={target.member}>
          {target.member}
        </span>
      )}
      {target.connected && (
        <button
          className="text-button desktop-handoff"
          type="button"
          onClick={() => void run({ kind: target.revision ? "takeControl" : "giveControl" })}
        >
          {target.revision ? tr("我来接管") : tr("交给 Agent")}
        </button>
      )}
      <button
        className="icon-button small"
        type="button"
        aria-label={tr("停止浏览器操控")}
        title={tr("停止浏览器操控")}
        onClick={() => void run({ kind: "stop" })}
      >
        <CircleStop size={15} aria-hidden="true" />
      </button>
      {error && (
        <span className="browser-target-error" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

export function TaskBrowserViews({
  control,
  manual,
  children,
}: {
  control: ReturnType<typeof useBrowserControl>;
  manual: boolean;
  children: ReactNode;
}) {
  const { taskPages, sessionId, error, run } = control;
  const [selected, setSelected] = useState<string>();
  const target =
    taskPages.find((page) => page.runId === selected) ??
    (selected !== "" || !manual ? taskPages[0] : undefined);
  if (!taskPages.length) return children;
  return (
    <>
      <div className="task-page-toolbar">
        <select
          aria-label={tr("浏览器页面")}
          value={target?.runId ?? ""}
          onChange={(event) => setSelected(event.target.value)}
        >
          {manual && <option value="">{tr("会话浏览器")}</option>}
          <optgroup label={tr("成员采集网页")}>
            {taskPages.map((page) => (
              <option key={page.runId} value={page.runId}>
                {page.member} {tr("· 网页")} {page.number}
              </option>
            ))}
          </optgroup>
        </select>
        {target && (
          <button
            className="icon-button small"
            type="button"
            aria-label={tr("停止选中网页")}
            title={tr("停止选中网页")}
            onClick={() => void run({ kind: "stopTaskPage", runId: target.runId })}
          >
            <CircleStop size={16} aria-hidden="true" />
          </button>
        )}
      </div>
      {error && (
        <small className="task-page-address" role="alert">
          {error}
        </small>
      )}
      {target ? (
        <>
          <small className="task-page-address" title={target.url}>
            {target.url}
          </small>
          {target.connecting ? (
            <p className="task-page-address" role="status">
              {tr("正在打开网页…")}
            </p>
          ) : (
            <TaskPagePreview key={target.runId} sessionId={sessionId} runId={target.runId} />
          )}
        </>
      ) : (
        children
      )}
    </>
  );
}

function TaskPagePreview({ sessionId, runId }: { sessionId: string; runId: string }) {
  const [frame, setFrame] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const next = await invoke<string>("browser_task_preview", { sessionId, runId });
        if (active) {
          setFrame(next);
          setError("");
        }
      } catch (e) {
        if (active) setError(errorMessage(e));
      } finally {
        if (active) timer = setTimeout(() => void refresh(), 850);
      }
    }
    void refresh();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [sessionId, runId]);
  return (
    <div className="task-page-preview">
      {frame && <img src={`data:image/jpeg;base64,${frame}`} alt={tr("选中的成员网页画面")} />}
      {(!frame || error) && <p role="status">{error || tr("正在读取画面…")}</p>}
    </div>
  );
}
