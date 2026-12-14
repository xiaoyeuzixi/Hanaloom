import { invoke } from "@tauri-apps/api/core";
import { Download } from "lucide-react";
import { useEffect, useState } from "react";
import { MarkdownBody } from "../../components/MarkdownBody";
import { Modal } from "../../components/Modal";
import type { ConversationDocument, DocumentSection } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { errorMessage } from "../../state/useApplication";
import "./conversation-export.css";

type ExportTarget = { sessionId: string; projectDirectory?: string };

function ExportPreview({
  sessionId,
  projectDirectory,
  close,
}: ExportTarget & { close: () => void }) {
  const [document, setDocument] = useState<ConversationDocument>();
  const [excluded, setExcluded] = useState<DocumentSection[]>([]);
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    void invoke<ConversationDocument>("conversation_document", { sessionId })
      .then((data) => {
        if (active) setDocument(data);
      })
      .catch((cause) => {
        if (active) setError(errorMessage(cause));
      });
    return () => {
      active = false;
    };
  }, [sessionId]);
  const selected = document?.parts.filter((p) => !excluded.includes(p.kind)) ?? [];
  const markdown =
    document && selected.length
      ? `${[document.heading, ...selected.map((p) => p.markdown)].join("\n\n")}\n`
      : "";
  async function save() {
    if (!markdown || saving) return;
    setSaving(true);
    setStatus("");
    setError("");
    try {
      const name = await invoke<string | null>("save_conversation_document", {
        sessionId,
        markdown,
        projectDirectory,
      });
      if (name) setStatus(tr("已保存 {0}", name));
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setSaving(false);
    }
  }
  return (
    <Modal title={tr("导出会话记录")} className="conversation-export" onClose={close}>
      {!!document?.parts.length && (
        <fieldset className="export-sections">
          <legend>{tr("包含内容")}</legend>
          {document.parts.map((part) => (
            <label key={part.kind}>
              <input
                type="checkbox"
                checked={!excluded.includes(part.kind)}
                disabled={saving}
                onChange={(event) => {
                  const include = event.currentTarget.checked;
                  setExcluded((old) =>
                    include ? old.filter((k) => k !== part.kind) : [...old, part.kind],
                  );
                  setStatus("");
                }}
              />
              {nativeText(part.label)}
            </label>
          ))}
        </fieldset>
      )}
      <section className="export-preview" aria-label={tr("Markdown 预览")}>
        {markdown ? (
          <MarkdownBody text={markdown} />
        ) : (
          <p role="status">
            {document
              ? document.parts.length
                ? tr("勾选要导出的内容。")
                : tr("此会话暂无可导出的回复、方案、来源或交付记录。")
              : error
                ? ""
                : tr("正在读取会话记录…")}
          </p>
        )}
      </section>
      <footer className="export-footer">
        {error ? (
          <span role="alert">{error}</span>
        ) : (
          <span role="status">{status || tr("预览已隐藏常见凭据和本机路径。")}</span>
        )}
        <button
          type="button"
          className="primary"
          disabled={!markdown || saving}
          onClick={() => void save()}
        >
          <Download size={15} aria-hidden="true" />
          {tr("保存 Markdown")}
        </button>
      </footer>
    </Modal>
  );
}

export function ConversationExport(target: ExportTarget) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        className="icon-button"
        type="button"
        title={tr("导出会话记录")}
        aria-label={tr("导出会话记录")}
        onClick={() => setOpen(true)}
      >
        <Download size={18} aria-hidden="true" />
      </button>
      {open && <ExportPreview {...target} close={() => setOpen(false)} />}
    </>
  );
}
