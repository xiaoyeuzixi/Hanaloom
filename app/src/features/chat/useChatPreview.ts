import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { coalesceReads } from "../../state/coalesceReads";

export function useChatPreview(runId?: string) {
  const [preview, setPreview] = useState<{ runId: string; text: string }>();
  useEffect(() => {
    if (!runId) return;
    let current = true;
    const { refresh, dispose } = coalesceReads(async () => {
      const next = await invoke<string | null>("chat_preview", { runId }).catch(() => null);
      if (current) setPreview(next ? { runId, text: next } : undefined);
    });
    const unlisten = listen<string>("chat-preview", (event) => {
      if (event.payload === runId) void refresh();
    });
    void unlisten.then(refresh).catch(() => {});
    return () => {
      current = false;
      dispose();
      void unlisten.then((stop) => stop()).catch(() => {});
    };
  }, [runId]);
  return preview?.runId === runId ? (preview?.text ?? "") : "";
}
