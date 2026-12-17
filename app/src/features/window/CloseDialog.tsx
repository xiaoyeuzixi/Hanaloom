import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Power } from "lucide-react";
import { type RefObject, useEffect, useRef, useState } from "react";
import { Modal } from "../../components/Modal";
import type { WindowCloseBehavior } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage, native } from "../../state/useApplication";

type WindowWork = { count: number; canHide: boolean };

export function CloseDialog({
  unsaved,
  behavior,
  onError,
}: {
  unsaved: RefObject<boolean>;
  behavior: WindowCloseBehavior;
  onError: (message: string) => void;
}) {
  const [closing, setClosing] = useState<(WindowWork & { unsaved: boolean }) | null>(null);
  const [error, setError] = useState("");
  const [remember, setRemember] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const busy = useRef(false);
  const behaviorRef = useRef(behavior);
  behaviorRef.current = behavior;

  useEffect(() => {
    if (!native) return;
    let disposed = false;
    const requestClose = async (fromTray: boolean) => {
      if (busy.current) return;
      busy.current = true;
      setError("");
      setRemember(false);
      try {
        const work = await invoke<WindowWork>("window_work").catch(() => null);
        if (disposed) return;
        const hasDraft =
          unsaved.current ||
          document.querySelector(
            '.chat-route:not([hidden]) textarea[data-guide="message"]:not(:placeholder-shown), dialog[open]:not(.exit-dialog, .settings-dialog)',
          ) !== null;
        const preferred = fromTray ? "ask" : behaviorRef.current;
        const next = { ...(work ?? { count: 0, canHide: false }), unsaved: hasDraft };
        if (preferred === "background" && next.canHide) {
          await invoke("hide_main");
        } else if (!next.count && preferred === "exit") {
          try {
            await invoke("exit_hanaloom");
          } catch (cause) {
            // 后台任务可能刚入队。由宿主最终检查，再用最新状态更新原弹窗。
            if (disposed) return;
            setClosing({ ...next, ...(await invoke<WindowWork>("window_work")) });
            setError(errorMessage(cause));
          }
        } else {
          setClosing(next);
        }
      } catch (cause) {
        if (!disposed) onError(errorMessage(cause));
      } finally {
        busy.current = false;
      }
    };
    const listeners = [
      getCurrentWindow().onCloseRequested((event) => {
        event.preventDefault();
        void requestClose(false);
      }),
      listen("request-app-exit", () => void requestClose(true)),
    ];
    for (const listener of listeners) {
      void listener.catch(() => onError(tr("退出保护未连接，请先保存当前内容。")));
    }
    return () => {
      disposed = true;
      for (const listener of listeners) void listener.then((off) => off()).catch(() => undefined);
    };
  }, [onError, unsaved]);

  const finish = async (choice: "background" | "exit") => {
    if (busy.current) return;
    busy.current = true;
    setSubmitting(true);
    setError("");
    try {
      await invoke("close_main", {
        behavior: choice,
        remember,
        stopWork: choice === "exit" && !!closing?.count,
      });
      setClosing(null);
    } catch (cause) {
      setError(errorMessage(cause));
      if (choice === "exit") {
        const work = await invoke<WindowWork>("window_work").catch(() => null);
        if (work) setClosing((current) => current && { ...current, ...work });
      }
    } finally {
      busy.current = false;
      setSubmitting(false);
    }
  };

  if (!closing) return null;
  return (
    <Modal
      title={tr("关闭 {0}", __APP_NAME__)}
      className="exit-dialog"
      icon={Power}
      tone={closing.count ? "warning" : undefined}
      onClose={() => {
        if (!busy.current) setClosing(null);
      }}
    >
      <div className="dialog-body">
        <p>
          {closing.count > 0
            ? tr(
                "还有 {0} 项工作在运行或排队。退出会停止这些工作，已保存的会话可在重开后查看。",
                closing.count,
              )
            : closing.unsaved
              ? tr("收起窗口可以保留正在编辑的内容。已保存到本机的草稿也可在重开后恢复。")
              : tr("应用将关闭。已保存的会话和草稿可在重开后查看。")}
        </p>
        {error && <p role="alert">{error}</p>}
        <label className="exit-remember">
          <input
            type="checkbox"
            checked={remember}
            disabled={submitting}
            onChange={(event) => setRemember(event.target.checked)}
          />
          {tr("下次不再提醒")}
        </label>
      </div>
      <footer className="modal-actions">
        <button
          type="button"
          className="text-button"
          disabled={submitting}
          onClick={() => setClosing(null)}
        >
          {tr("返回窗口")}
        </button>
        <button
          type="button"
          className={`${closing.canHide ? "secondary" : "primary"}${closing.count ? " destructive" : ""}`}
          disabled={submitting}
          onClick={() => void finish("exit")}
        >
          {closing.count ? tr("停止并退出") : tr("退出应用")}
        </button>
        {closing.canHide && (
          <button
            type="button"
            className="primary"
            disabled={submitting}
            onClick={() => void finish("background")}
          >
            {tr("在后台运行")}
          </button>
        )}
      </footer>
    </Modal>
  );
}
