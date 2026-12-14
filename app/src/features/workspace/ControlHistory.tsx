import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { History } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { Modal } from "../../components/Modal";
import type { ControlHistoryPage, ControlOutcome } from "../../generated/contracts";
import { coalesceReads } from "../../state/coalesceReads";
import { errorMessage } from "../../state/useApplication";

const outcomes: Record<ControlOutcome, string> = {
  completed: "已完成",
  rejected: "未执行",
  unconfirmed: "待核对",
};

export function ControlHistory({ session }: { session: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        className="icon-button small"
        aria-label="操控记录"
        aria-haspopup="dialog"
        title="操控记录"
        onClick={() => setOpen(true)}
      >
        <History size={16} aria-hidden="true" />
      </button>
      {open && <HistoryDialog session={session} close={() => setOpen(false)} />}
    </>
  );
}

function HistoryDialog({ session, close }: { session: string; close: () => void }) {
  const heading = useId();
  const [cursors, setCursors] = useState<number[]>([]);
  const [page, setPage] = useState<ControlHistoryPage>();
  const [error, setError] = useState("");
  const before = cursors.at(-1);
  useEffect(() => {
    let active = true;
    const reads = coalesceReads(async () => {
      try {
        const next = await invoke<ControlHistoryPage>("control_history", {
          sessionId: session,
          before,
        });
        if (active) {
          setPage(next);
          setError("");
        }
      } catch (failure) {
        if (active) setError(errorMessage(failure));
      }
    });
    const subscription = listen<string>("control-history-changed", ({ payload }) => {
      if (payload === session) void reads.refresh();
    });
    void subscription.then(reads.refresh, reads.refresh);
    return () => {
      active = false;
      reads.dispose();
      void subscription.then((stop) => stop()).catch(() => {});
    };
  }, [session, before]);
  const next = page?.nextBefore;
  return (
    <Modal title="操控记录" className="control-history-modal" onClose={close}>
      <section className="control-history" aria-labelledby={heading}>
        <p id={heading} className="control-history-caption">
          外部 MCP · 当前会话
        </p>
        {error && (
          <p className="workspace-note" role="alert">
            {error}
          </p>
        )}
        {!page && !error && (
          <p className="workspace-note" role="status">
            正在读取操控记录…
          </p>
        )}
        {page && !page.receipts.length && <p className="workspace-note">暂无操控记录</p>}
        <ul className="control-history-list">
          {page?.receipts.map((receipt) => (
            <li key={receipt.sequence}>
              <div>
                <strong>{receipt.action}</strong>
                <small>
                  {receipt.surface === "browser" ? "浏览器" : "桌面"} ·{" "}
                  <time dateTime={receipt.recordedAt}>
                    {new Date(receipt.recordedAt).toLocaleString()}
                  </time>
                </small>
              </div>
              <span data-outcome={receipt.outcome}>{outcomes[receipt.outcome]}</span>
            </li>
          ))}
        </ul>
        {(before !== undefined || next != null) && (
          <nav className="workspace-pages" aria-label="操控记录分页">
            <button
              type="button"
              disabled={!before}
              onClick={() => {
                setPage(undefined);
                setCursors(cursors.slice(0, -1));
              }}
            >
              较新记录
            </button>
            <span>第 {cursors.length + 1} 页</span>
            <button
              type="button"
              disabled={!next}
              onClick={() => {
                if (!next) return;
                setPage(undefined);
                setCursors([...cursors, next]);
              }}
            >
              较早记录
            </button>
          </nav>
        )}
      </section>
    </Modal>
  );
}
