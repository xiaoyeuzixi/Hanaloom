import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import type { AppError, ChatStart, ChatStarted, Command, Snapshot } from "../generated/contracts";
import { tr } from "../i18n.ts";
import { nativeText } from "../nativeText";
import { coalesceReads } from "./coalesceReads";

export const native = isTauri();

export function errorMessage(error: unknown): string {
  if (typeof error === "object" && error !== null && "message" in error) {
    return nativeText(String((error as AppError).message));
  }
  return tr("操作未完成，请重试。你的输入已保留。");
}

export function useApplication() {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const current = useRef<Snapshot | null>(null);
  const writing = useRef(false);
  const starting = useRef(0);
  const deferredRevision = useRef(-1);
  const accept = useCallback((next: Snapshot) => {
    // 同一提交的通知与回执可能先后到达，只替换一次快照。
    if (!current.current || next.revision > current.current.revision) {
      current.current = next;
      setSnapshot(next);
    }
  }, []);
  const read = useCallback(async () => {
    const next = await invoke<Snapshot | null>("snapshot", {
      knownRevision: current.current?.revision ?? null,
    });
    if (next) accept(next);
    if (!current.current) throw new Error(tr("应用状态尚未就绪。"));
    return current.current;
  }, [accept]);
  const refresh = useCallback(async () => {
    if (!native) return;
    try {
      await read();
      setError("");
    } catch (e) {
      setError(errorMessage(e));
    }
  }, [read]);
  const flushUpdates = useCallback(() => {
    if (writing.current || starting.current) return;
    if (deferredRevision.current > (current.current?.revision ?? -1)) void refresh();
    deferredRevision.current = -1;
  }, [refresh]);
  const startChat = useCallback(
    async (input: ChatStart) => {
      starting.current++;
      try {
        const result = await invoke<ChatStarted>("chat_start", { input });
        accept(result.snapshot);
        return result;
      } finally {
        starting.current--;
        flushUpdates();
      }
    },
    [accept, flushUpdates],
  );

  useEffect(() => {
    const reads = coalesceReads(refresh);
    let disposed = false;
    let unlisten: (() => void) | undefined;
    if (native) {
      void listen<number>("state-committed", ({ payload }) => {
        if (disposed || payload <= (current.current?.revision ?? -1)) return;
        if (writing.current || starting.current) {
          deferredRevision.current = Math.max(deferredRevision.current, payload);
        } else void reads.refresh();
      })
        .then((stop) => {
          if (disposed) stop();
          else unlisten = stop;
        })
        .catch(() => {
          if (!disposed) setError(tr("实时同步连接失败，重新聚焦窗口可刷新状态。"));
        })
        .finally(reads.refresh);
      window.addEventListener("focus", reads.refresh);
    }
    return () => {
      disposed = true;
      reads.dispose();
      unlisten?.();
      window.removeEventListener("focus", reads.refresh);
    };
  }, [refresh]);

  const mutate = useCallback(
    async (command: Command): Promise<Snapshot | null> => {
      if (!native || !current.current || writing.current) return null;
      const before = current.current;
      writing.current = true;
      setBusy(true);
      setError("");
      const submit = async (base: Snapshot) => {
        const reply = await invoke<Snapshot | Pick<Snapshot, "revision" | "view">>("mutate", {
          mutation: { expectedRevision: base.revision, command },
          compact: true,
        });
        // 完整快照可能移除了可选字段。只有导航回执可以合并到发起操作时的版本。
        return "sessions" in reply ? reply : { ...base, ...reply };
      };
      try {
        let result: Snapshot;
        try {
          result = await submit(before);
        } catch (e) {
          if (
            typeof e !== "object" ||
            e === null ||
            !("code" in e) ||
            e.code !== "conflict" ||
            command.type !== "navigate"
          ) {
            throw e;
          }
          // 视图操作可以在同一会话重新提交。切换目标或编辑数据仍沿用原修订校验。
          const latest = await read();
          if (
            latest.view !== before.view ||
            latest.activeSessionId !== before.activeSessionId ||
            latest.chatDraft?.id !== before.chatDraft?.id ||
            latest.settingsTab !== before.settingsTab
          ) {
            return null;
          }
          result = await submit(latest);
        }
        accept(result);
        return result;
      } catch (e) {
        setError(errorMessage(e));
        return null;
      } finally {
        writing.current = false;
        setBusy(false);
        flushUpdates();
      }
    },
    [accept, flushUpdates, read],
  );

  return { snapshot, error, setError, busy, mutate, refresh, accept, read, startChat };
}
