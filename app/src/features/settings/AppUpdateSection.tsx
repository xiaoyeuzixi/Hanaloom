import { openUrl } from "@tauri-apps/plugin-opener";
import { ExternalLink } from "lucide-react";
import { useState } from "react";
import { Modal } from "../../components/Modal";
import type { AppUpdateStatus } from "../../generated/contracts";
import { errorMessage, native } from "../../state/useApplication";
import type { AppUpdateControl } from "./useAppUpdate";

const statusLabels: Record<AppUpdateStatus, string> = {
  closed: "更新通道尚未开放",
  idle: "可以检查更新",
  checking: "正在检查更新…",
  current: "已是最新版本",
  available: "有可用更新",
  downloading: "正在下载…",
  ready: "已验签，可以安装",
  installing: "正在准备重启…",
  failed: "检查更新失败",
};

export function AppUpdateSection({
  update: { state, run, error, setError, busy },
  unsaved,
}: {
  update: AppUpdateControl;
  unsaved: boolean;
}) {
  const [confirming, setConfirming] = useState<string | null>(null);
  const status = state?.status ?? "closed";
  const operationId = state?.operationId;
  const checking = status === "checking";
  const downloading = status === "downloading";
  const installing = status === "installing";
  const available = status === "available";
  const ready = status === "ready";
  const received = state?.received ?? 0;
  const total = state?.total ?? undefined;
  const label =
    native && !state
      ? error
        ? "无法读取更新状态"
        : "正在读取版本信息…"
      : downloading && total && total === received
        ? "正在校验安装包…"
        : statusLabels[status];
  const showConfirm = confirming !== null && confirming === operationId && ready;
  const feedback = error || state?.error?.message;
  return (
    <section className="settings-section app-update">
      <div className="app-update-heading">
        <h3>版本与更新</h3>
        <span className="version">v{state?.version ?? __APP_VERSION__}</span>
      </div>
      <div className="update-state" role="status">
        <span>{label}</span>
        {state?.updateVersion && <span className="app-update-version">v{state.updateVersion}</span>}
      </div>
      {state?.installedVersion && <p>已更新到 v{state.installedVersion}。</p>}
      {state?.installRequested && ready && (
        <p>外部 Agent 请求安装。请检查当前工作，再决定是否重启。</p>
      )}
      {downloading && (
        <div className="app-update-progress">
          <progress aria-label="下载进度" max={total ?? 1} value={total ? received : undefined} />
          <span>{(received / (1024 * 1024)).toFixed(1)} MiB</span>
        </div>
      )}
      {state?.notes && (
        <details className="app-update-notes">
          <summary>更新说明</summary>
          <p>{state.notes}</p>
        </details>
      )}
      {feedback && (
        <p className="app-update-error" role="alert">
          {feedback}
        </p>
      )}
      <div className="app-update-actions">
        {state && status !== "closed" && !downloading && !ready && !installing && (
          <button
            type="button"
            className="secondary"
            disabled={busy || checking}
            onClick={() => void run({ action: "check" })}
          >
            {checking ? "检查中…" : "检查更新"}
          </button>
        )}
        {operationId && available && (
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => void run({ action: "download", operationId })}
          >
            下载更新
          </button>
        )}
        {operationId && downloading && (
          <button
            type="button"
            className="secondary"
            disabled={busy}
            onClick={() => void run({ action: "cancel", operationId })}
          >
            取消下载
          </button>
        )}
        {operationId && ready && (
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => setConfirming(operationId)}
          >
            安装并重启
          </button>
        )}
        {operationId && (ready || available) && (state?.notify || state?.installRequested) && (
          <button
            type="button"
            className="text-button"
            disabled={busy}
            onClick={() => void run({ action: "remindLater", operationId })}
          >
            稍后提醒
          </button>
        )}
        {state?.releasePage && (
          <button
            type="button"
            className="text-button app-update-link"
            onClick={() =>
              void openUrl(state.releasePage).catch((cause) => setError(errorMessage(cause)))
            }
          >
            GitHub 版本与源码 <ExternalLink size={13} aria-hidden />
          </button>
        )}
      </div>
      {state && status !== "closed" && (
        <div className="app-update-preferences">
          <label className="motion-preference">
            <input
              type="checkbox"
              checked={state.automatic}
              disabled={busy || installing}
              onChange={(event) =>
                void run({ action: "setAutomatic", enabled: event.target.checked })
              }
            />
            自动检查更新
          </label>
          {state.checkedAt !== null && (
            <span>上次检查 {new Date(state.checkedAt * 1000).toLocaleString("zh-CN")}</span>
          )}
        </div>
      )}
      {showConfirm && (
        <Modal title={`安装 v${state?.updateVersion ?? ""}`} onClose={() => setConfirming(null)}>
          <div className="guide">
            <p>安装需要重启 {__APP_NAME__}。重新打开后可以继续当前会话。</p>
            {unsaved && <p role="alert">请先保存正在编辑的内容。</p>}
            {error && <p role="alert">{error}</p>}
            <div className="modal-actions">
              <button type="button" className="text-button" onClick={() => setConfirming(null)}>
                返回
              </button>
              <button
                type="button"
                className="primary"
                disabled={busy || unsaved}
                onClick={() => void run({ action: "install", operationId: confirming })}
              >
                确认安装
              </button>
            </div>
          </div>
        </Modal>
      )}
    </section>
  );
}
