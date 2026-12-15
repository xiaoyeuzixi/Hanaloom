import { Check, Download } from "lucide-react";
import { useState } from "react";
import type { VoicePackAction } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { useVoicePack, voicePack } from "../../state/voicePack";

export function VoicePackSection() {
  const pack = useVoicePack();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  if (!pack) return null;
  const { status, total, received } = pack;
  const active = status === "downloading" || status === "installing";
  const available = status === "missing" || status === "failed";
  const size = `${Math.ceil(total / 1024 ** 2)} MiB`;
  const labels = {
    checking: tr("正在检查…"),
    missing: tr("下载后，聊天输入框会显示麦克风。"),
    downloading: `${tr("正在下载…")} ${((received / total) * 100).toFixed(1)}%`,
    installing: tr("正在校验并安装…"),
    cancelling: tr("正在取消…"),
    ready: tr("点击麦克风开始听写，再次点击完成。"),
    removing: tr("正在移除…"),
    failed: pack.error ? errorMessage(pack.error) : "",
  };

  async function run(action: VoicePackAction) {
    setPending(true);
    setError("");
    try {
      await voicePack(action);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setPending(false);
    }
  }

  return (
    <section className="settings-section voice-pack" aria-labelledby="voice-title">
      <h3 id="voice-title">{tr("语音输入")}</h3>
      <div className="voice-row">
        <div>
          <strong>
            {tr("中英文离线语音包")}
            {status === "ready" && (
              <span className="voice-installed">
                <Check size={13} aria-hidden="true" />
                {tr("已安装")}
              </span>
            )}
          </strong>
          <p role="status" data-error={!!error || status === "failed" || undefined}>
            {error || labels[status]}
          </p>
        </div>
        {available && (
          <button
            type="button"
            className="secondary"
            disabled={pending}
            onClick={() => void run("download")}
          >
            <Download size={14} aria-hidden="true" />
            {status === "failed" ? tr("重试") : tr("下载 · {0}", size)}
          </button>
        )}
        {active && (
          <button
            type="button"
            className="secondary"
            disabled={pending}
            onClick={() => void run("cancel")}
          >
            {tr("取消")}
          </button>
        )}
        {(status === "ready" || (status === "failed" && pack.error?.code !== "voice_network")) && (
          <button
            type="button"
            className="secondary"
            disabled={pending}
            onClick={() => void run("remove")}
          >
            {tr("移除")}
          </button>
        )}
      </div>
      {status === "downloading" && (
        <progress value={received} max={total} aria-label={tr("语音包下载进度")} />
      )}
      <p>{tr("支持中英混合听写。音频仅在本机处理，不保存录音。")}</p>
    </section>
  );
}
