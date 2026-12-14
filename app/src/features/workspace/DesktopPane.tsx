import { invoke } from "@tauri-apps/api/core";
import { ExternalLink, Monitor, RefreshCw, Square } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { CompactSelect } from "../../components/CompactSelect";
import type { DesktopCommand, DesktopWindow } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { useControlState } from "./useControlState";

let generation = Date.now() * 1000;

export function useDesktopControl(session: string, enabled: boolean) {
  const { state, error, execute } = useControlState("desktop_control", session, enabled);
  const [busy, setBusy] = useState<DesktopCommand["kind"] | "prepare">();
  const pending = useRef(false);

  async function run(command: DesktopCommand | "prepare") {
    if (!enabled || !session || pending.current) return;
    pending.current = true;
    setBusy(command === "prepare" ? command : command.kind);
    try {
      await execute(() =>
        command === "prepare"
          ? invoke("desktop_prepare", { sessionId: session })
          : invoke("desktop_control", { sessionId: session, action: command }),
      );
    } finally {
      pending.current = false;
      setBusy(undefined);
    }
  }
  return { state, busy, error, run };
}

export function DesktopPane({
  session,
  control,
  archived,
}: {
  session: string;
  control: ReturnType<typeof useDesktopControl>;
  archived: boolean;
}) {
  const { state, busy, error, run } = control;
  const target = state?.target;
  const [windows, setWindows] = useState<DesktopWindow[]>();
  const [listing, setListing] = useState(false);
  const [listError, setListError] = useState("");
  const [reload, setReload] = useState(0);
  // biome-ignore lint/correctness/useExhaustiveDependencies: 刷新按钮显式发起下一次枚举。
  useEffect(() => {
    if (archived) return;
    let active = true;
    setListing(true);
    setListError("");
    void invoke<DesktopWindow[]>("desktop_windows", { sessionId: session }).then(
      (list) => {
        if (active) {
          setWindows(list);
          setListing(false);
        }
      },
      (e) => {
        if (active) {
          setWindows([]);
          setListError(errorMessage(e));
          setListing(false);
        }
      },
    );
    return () => {
      active = false;
    };
  }, [session, reload, archived]);

  if (archived)
    return <div className="workspace-empty desktop-empty">{tr("恢复会话后可连接桌面窗口。")}</div>;
  const selected = target?.window;
  const available = windows ?? [];
  const choices =
    selected && !available.some((window) => window.id === selected.id)
      ? [selected, ...available]
      : available;
  const owner =
    target &&
    (!target.connected
      ? tr("窗口已断开")
      : (target.member ?? (target.agentEnabled ? tr("Agent 可操作") : tr("由你操作"))));

  return (
    <div className="workspace-desktop">
      <div className="desktop-window-toolbar">
        <Monitor size={16} aria-hidden="true" />
        <CompactSelect
          aria-label={tr("桌面窗口")}
          className="desktop-window-picker"
          label={selected?.title ?? tr("选择窗口")}
          title={selected?.title}
          value={selected?.id ?? ""}
          disabled={listing || !!busy || !choices.length}
          onValueChange={(id) => void run({ kind: "select", id })}
        >
          <option value="" disabled>
            {tr("选择窗口")}
          </option>
          {choices.map((window) => (
            <option key={window.id} value={window.id}>
              {window.title} · {window.application}
            </option>
          ))}
        </CompactSelect>
        <button
          type="button"
          className="icon-button small"
          aria-label={tr("刷新桌面窗口")}
          title={tr("刷新窗口")}
          disabled={listing || !!busy}
          onClick={() => setReload((key) => key + 1)}
        >
          <RefreshCw size={15} aria-hidden="true" />
        </button>
      </div>
      {(error || listError) && (
        <p className="workspace-note desktop-notice" role="alert">
          {error || listError}
        </p>
      )}
      {target && state ? (
        <>
          <div className="desktop-window-controls">
            <span
              className="desktop-operation-owner"
              data-active={target.agentEnabled}
              role="status"
              title={owner ?? undefined}
            >
              {owner}
              {target.busy ? tr(" · 操作中") : ""}
            </span>
            {state.prepared ? (
              <button
                type="button"
                className="desktop-handoff"
                disabled={!!busy || !target.connected || (!target.agentEnabled && target.busy)}
                onClick={() =>
                  void run({ kind: target.agentEnabled ? "takeControl" : "giveControl" })
                }
              >
                {target.agentEnabled ? tr("我来接管") : tr("交给 Agent")}
              </button>
            ) : (
              <button
                type="button"
                className="desktop-handoff"
                disabled={!!busy}
                onClick={() => void run("prepare")}
              >
                {busy === "prepare" ? tr("正在准备…") : tr("准备桌面操控")}
              </button>
            )}
            <button
              type="button"
              className="icon-button small"
              aria-label={tr("切到原窗口")}
              title={tr("切到原窗口")}
              disabled={!!busy || target.busy}
              onClick={() => void run({ kind: "focus" })}
            >
              <ExternalLink size={14} aria-hidden="true" />
            </button>
            <button
              type="button"
              className="icon-button small"
              aria-label={tr("停止桌面操控")}
              title={tr("停止操控")}
              disabled={!!busy}
              onClick={() => void run({ kind: "stop" })}
            >
              <Square size={13} aria-hidden="true" />
            </button>
          </div>
          {target.connected ? (
            <Preview key={target.window.id} session={state.sessionId} windowId={target.window.id} />
          ) : (
            <div className="desktop-preview">
              <p className="workspace-note">{tr("恢复原窗口或重新选择。")}</p>
            </div>
          )}
          {target.lastAction && (
            <p className="desktop-last-action" title={target.lastAction}>
              {target.lastAction}
            </p>
          )}
        </>
      ) : (
        <div className="workspace-empty desktop-empty">
          <Monitor size={24} aria-hidden="true" />
          <p role="status">
            {listing || !windows
              ? tr("正在读取已打开的窗口…")
              : windows.length
                ? tr("选择当前会话要查看的窗口。")
                : tr("请打开应用，再刷新窗口列表。")}
          </p>
        </div>
      )}
    </div>
  );
}

function Preview({ session, windowId }: { session: string; windowId: string }) {
  const [error, setError] = useState("");
  const [ready, setReady] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const surface = useRef<HTMLCanvasElement>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: 重试需要签发新的预览序号。
  useEffect(() => {
    let stop = () => {};
    function start() {
      stop();
      if (document.hidden) return;
      const request = ++generation;
      const started = performance.now();
      let after = 0;
      let active = true;
      let timer = 0;
      const read = async () => {
        try {
          const bytes = await invoke<ArrayBuffer>("desktop_preview", {
            sessionId: session,
            windowId,
            generation: request,
            enabled: true,
            after,
          });
          if (!active) return;
          if (bytes.byteLength > 4) {
            const sequence = new DataView(bytes).getUint32(0, true);
            const image = await createImageBitmap(
              new Blob([bytes.slice(4)], { type: "image/png" }),
            );
            try {
              const canvas = surface.current;
              if (!active || !canvas) return;
              const context = canvas.getContext("2d", { alpha: false });
              if (!context) throw new Error(tr("无法显示窗口预览。"));
              if (canvas.width !== image.width || canvas.height !== image.height) {
                canvas.width = image.width;
                canvas.height = image.height;
              }
              context.drawImage(image, 0, 0);
              canvas.dataset.sequence = String(sequence);
              if (!after) {
                setError("");
                setReady(true);
              }
              after = sequence;
            } finally {
              image.close();
            }
          } else if (!after && performance.now() - started > 5000) {
            throw new Error(tr("没有收到窗口画面。请恢复原窗口后重试。"));
          }
          timer = window.setTimeout(() => void read(), 70);
        } catch (e) {
          if (active) {
            setError(errorMessage(e));
            stop();
          }
        }
      };
      stop = () => {
        if (!active) return;
        active = false;
        window.clearTimeout(timer);
        void invoke("desktop_preview", {
          sessionId: session,
          windowId,
          generation: request,
          enabled: false,
          after,
        }).catch(() => {});
      };
      void read();
    }
    start();
    document.addEventListener("visibilitychange", start);
    return () => {
      document.removeEventListener("visibilitychange", start);
      stop();
    };
  }, [session, windowId, attempt]);

  return (
    <div className="desktop-preview">
      <canvas
        role="img"
        aria-label={tr("桌面窗口实时预览")}
        ref={surface}
        hidden={!ready || !!error}
      />
      {(!ready || error) && (
        <div className="desktop-preview-message">
          <p role={error ? "alert" : "status"}>{error || tr("正在连接窗口预览…")}</p>
          {error && (
            <button
              type="button"
              className="text-button"
              onClick={() => {
                setReady(false);
                setError("");
                setAttempt((key) => key + 1);
              }}
            >
              {tr("重试预览")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
