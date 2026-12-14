import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import type { RunCacheAction, RunCacheResult } from "../../generated/contracts";
import { errorMessage, native } from "../../state/useApplication";
import { DiagnosticsExport } from "./DiagnosticsExport";

function formatSize(bytes: number) {
  const mib = 1024 ** 2;
  if (bytes >= mib * 1024) return `${(bytes / (mib * 1024)).toFixed(2)} GiB`;
  if (bytes >= mib) return `${(bytes / mib).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

export function RunCacheSection() {
  const [result, setResult] = useState<RunCacheResult>();
  const [operation, setOperation] = useState<RunCacheAction | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!native) return;
    let alive = true;
    let cleaned = false;
    const subscription = listen<RunCacheResult>("run-cache-changed", ({ payload }) => {
      if (alive) {
        cleaned = true;
        setResult(payload);
        setError("");
      }
    });
    void subscription
      .then(() => invoke<RunCacheResult>("run_cache", { action: "inspect" }))
      .then((value) => {
        if (alive && !cleaned) setResult(value);
      })
      .catch((cause) => {
        if (alive && !cleaned) setError(errorMessage(cause));
      });
    return () => {
      alive = false;
      void subscription.then((off) => off()).catch(() => undefined);
    };
  }, []);

  async function run(action: RunCacheAction) {
    if (operation) return;
    setOperation(action);
    setError("");
    try {
      setResult(await invoke<RunCacheResult>("run_cache", { action }));
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setOperation(null);
    }
  }

  const canClean = (result?.profiles ?? 0) > 0;
  return (
    <section className="settings-section" aria-labelledby="run-cache-heading">
      <h3 id="run-cache-heading">本机存储</h3>
      <div className="storage-setting-row">
        <div>
          <strong>运行缓存</strong>
          <p className="field-hint" role="status">
            {operation === "clean"
              ? "正在清理…"
              : result
                ? result.removed
                  ? `已清理 ${formatSize(result.removedBytes)} · 剩余可清理 ${formatSize(result.bytes)}`
                  : `可清理 ${formatSize(result.bytes)}`
                : error
                  ? "缓存大小暂不可用"
                  : "正在检查缓存…"}
          </p>
        </div>
        <button
          type="button"
          className="secondary"
          disabled={!native || !!operation || (!result && !error)}
          onClick={() => void run(canClean ? "clean" : "inspect")}
        >
          {operation === "clean" ? "正在清理…" : canClean ? "清理缓存" : "重新检查"}
        </button>
      </div>
      <p className="field-hint">清理已退出 Agent 的临时配置。会话、项目文件和交付物安全保留。</p>
      {error && <p role="alert">{error}</p>}
      {!!result?.errors && (
        <p role="alert">有 {result.errors} 个临时目录无法处理，可稍后重新检查。</p>
      )}
      <DiagnosticsExport />
    </section>
  );
}
