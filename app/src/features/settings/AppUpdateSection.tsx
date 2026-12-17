import { openUrl } from "@tauri-apps/plugin-opener";
import { Download, ExternalLink, Sparkles } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Modal } from "../../components/Modal";
import type { AppUpdateStatus } from "../../generated/contracts";
import { currentLocale, tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { errorMessage, native } from "../../state/useApplication";
import { releaseNotes } from "./releaseNotes";
import type { AppUpdateControl } from "./useAppUpdate";

const statusLabels: Record<AppUpdateStatus, string> = {
  get closed() {
    return tr("更新通道尚未开放");
  },
  get idle() {
    return tr("可以检查更新");
  },
  get checking() {
    return tr("正在检查更新…");
  },
  get current() {
    return tr("已是最新版本");
  },
  get available() {
    return tr("有可用更新");
  },
  get downloading() {
    return tr("正在下载…");
  },
  get ready() {
    return tr("已验签，可以安装");
  },
  get installing() {
    return tr("正在准备重启…");
  },
  get failed() {
    return tr("检查更新失败");
  },
};

function ReleaseNotes({ text, current = false }: { text: string; current?: boolean }) {
  const body = useRef<HTMLParagraphElement>(null);
  const id = useId();
  const [expanded, setExpanded] = useState(false);
  const [overflow, setOverflow] = useState(false);
  useLayoutEffect(() => {
    const element = body.current;
    if (!element || expanded) return;
    const measure = () => setOverflow(element.scrollHeight > element.clientHeight + 1);
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    measure();
    return () => observer.disconnect();
  }, [expanded]);
  return (
    <div className="app-update-notes">
      <div className="app-update-notes-heading">
        <Sparkles size={15} aria-hidden />
        <strong>{current ? tr("当前版本更新内容") : tr("本次更新")}</strong>
        {overflow && (
          <button
            type="button"
            className="text-button"
            aria-expanded={expanded}
            aria-controls={id}
            onClick={() => setExpanded(!expanded)}
          >
            {expanded ? tr("收起全文") : tr("展开全文")}
          </button>
        )}
      </div>
      <p ref={body} id={id} className={expanded ? undefined : "notes-preview"}>
        {text}
      </p>
    </div>
  );
}

export function AppUpdateSection({
  update: { state, run, error, setError, busy },
  unsaved,
}: {
  update: AppUpdateControl;
  unsaved: boolean;
}) {
  const [confirming, setConfirming] = useState<string | null>(null);
  const section = useRef<HTMLElement>(null);
  const candidate = state?.updateVersion;
  const notes = releaseNotes(candidate ? state.notes : __APP_RELEASE_NOTES__, currentLocale());
  useEffect(() => {
    if (candidate) section.current?.scrollIntoView({ block: "nearest" });
  }, [candidate]);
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
        ? tr("无法读取更新状态")
        : tr("正在读取版本信息…")
      : downloading && total && total === received
        ? tr("正在校验安装包…")
        : statusLabels[status];
  const showConfirm = confirming !== null && confirming === operationId && ready;
  const feedback = error || (state?.error && nativeText(state.error.message));
  return (
    <section ref={section} className="settings-section app-update">
      <div className="app-update-heading">
        <h3>{tr("版本与更新")}</h3>
        <span className="version">v{state?.version ?? __APP_VERSION__}</span>
      </div>
      <div className="update-state" role="status">
        <span>{label}</span>
        {state?.updateVersion && <span className="app-update-version">v{state.updateVersion}</span>}
      </div>
      {!candidate && state?.installedVersion && (
        <p>{tr("已更新到 v{0}。", state.installedVersion)}</p>
      )}
      {state?.installRequested && ready && (
        <p>{tr("外部 Agent 请求安装。请检查当前工作，再决定是否重启。")}</p>
      )}
      {downloading && (
        <div className="app-update-progress">
          <progress
            aria-label={tr("下载进度")}
            max={total ?? 1}
            value={total ? received : undefined}
          />
          <span>{(received / (1024 * 1024)).toFixed(1)} MiB</span>
        </div>
      )}
      {notes && <ReleaseNotes key={notes} text={notes} current={!candidate} />}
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
            {checking ? tr("检查中…") : tr("检查更新")}
          </button>
        )}
        {operationId && available && (
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => void run({ action: "download", operationId })}
          >
            {tr("下载更新")}
          </button>
        )}
        {operationId && downloading && (
          <button
            type="button"
            className="secondary"
            disabled={busy}
            onClick={() => void run({ action: "cancel", operationId })}
          >
            {tr("取消下载")}
          </button>
        )}
        {operationId && ready && (
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => setConfirming(operationId)}
          >
            {tr("安装并重启")}
          </button>
        )}
        {operationId && (ready || available) && (state?.notify || state?.installRequested) && (
          <button
            type="button"
            className="text-button"
            disabled={busy}
            onClick={() => void run({ action: "remindLater", operationId })}
          >
            {tr("稍后提醒")}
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
            {tr("GitHub 版本与源码")} <ExternalLink size={13} aria-hidden />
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
            {tr("自动检查更新")}
          </label>
          {state.checkedAt !== null && (
            <span>
              {tr("上次检查")} {new Date(state.checkedAt * 1000).toLocaleString(currentLocale())}
            </span>
          )}
        </div>
      )}
      {showConfirm && (
        <Modal
          title={tr("安装 v{0}", state?.updateVersion ?? "")}
          icon={Download}
          className="update-dialog"
          onClose={() => setConfirming(null)}
        >
          <div className="dialog-body">
            {notes && <ReleaseNotes key={notes} text={notes} />}
            <p>
              {tr("安装需要重启")} {__APP_NAME__}
              {tr("。重新打开后可以继续当前会话。")}
            </p>
            {unsaved && <p role="alert">{tr("请先保存正在编辑的内容。")}</p>}
            {error && <p role="alert">{error}</p>}
          </div>
          <footer className="modal-actions">
            <button type="button" className="secondary" onClick={() => setConfirming(null)}>
              {tr("返回")}
            </button>
            <button
              type="button"
              className="primary"
              disabled={busy || unsaved}
              onClick={() => void run({ action: "install", operationId: confirming })}
            >
              {tr("确认安装")}
            </button>
          </footer>
        </Modal>
      )}
    </section>
  );
}
