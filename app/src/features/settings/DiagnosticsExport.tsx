import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { tr } from "../../i18n.ts";
import { errorMessage, native } from "../../state/useApplication";

export function DiagnosticsExport() {
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState("");
  const [error, setError] = useState("");

  async function save() {
    setSaving(true);
    setSaved("");
    setError("");
    try {
      setSaved((await invoke<string | null>("save_diagnostics")) ?? "");
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      <div className="storage-setting-row">
        <div>
          <strong>{tr("运行诊断")}</strong>
          <p className="field-hint">{tr("版本、系统及近期运行结果")}</p>
        </div>
        <button
          type="button"
          className="secondary"
          disabled={!native || saving}
          onClick={() => void save()}
        >
          {saving ? tr("正在导出…") : tr("导出诊断…")}
        </button>
      </div>
      {saved && (
        <p role="status">
          {tr("已保存")} {saved}
        </p>
      )}
      {error && <p role="alert">{error}</p>}
    </>
  );
}
