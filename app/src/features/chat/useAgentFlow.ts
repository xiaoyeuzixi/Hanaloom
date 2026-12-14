import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import type { AgentFlow, AgentSignal, AgentWait, ChatRun } from "../../generated/contracts";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { errorMessage } from "../../state/useApplication";

/** 运行图关闭即脱离订阅。历史首屏与手动翻页不触发实时动效。 */
export function useAgentFlow(
  root: ChatRun,
  peers: ChatRun[] = [],
  mode: "inline" | "detail" | "covered" = "detail",
) {
  const [signals, setSignals] = useState<AgentSignal[]>([]);
  const [waiting, setWaiting] = useState<AgentWait[]>([]);
  const [roles, setRoles] = useState<AgentFlow["roles"]>({});
  const [pulses, setPulses] = useState<AgentSignal[]>([]);
  const [more, setMore] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const active = useRef(false);
  active.current = [root, ...peers].some(
    (run) => run.status === "running" || run.status === "cancelling",
  );
  const request = useRef(0);
  const { id, sessionId } = root;
  useEffect(() => {
    if (mode === "covered") {
      setPulses([]);
      return;
    }
    let after: number | null = null;
    let received = 0;
    let disposed = false;
    let expire: number | undefined;
    const reads = watchChanges({
      subscribe: chatChanges(sessionId),
      delay: 90,
      read: async () => {
        const next: AgentSignal[] = [];
        let page: AgentFlow;
        const initial = after === null;
        let cursor = after;
        do {
          page = await invoke<AgentFlow>("agent_flow", { root: id, after: cursor, before: null });
          next.push(...page.signals);
          cursor = page.signals.at(-1)?.sequence ?? cursor ?? 0;
        } while (!disposed && !initial && page.more && page.signals.length);
        return { next, page, cursor, initial };
      },
      update: ({ next, page, cursor, initial }) => {
        after = cursor;
        received += next.length;
        setError("");
        setWaiting((prev) => (!prev.length && !page.waiting.length ? prev : page.waiting));
        setRoles((prev) => {
          const keys = Object.keys(page.roles);
          return keys.length === Object.keys(prev).length &&
            keys.every((k) => page.roles[k] === prev[k])
            ? prev
            : page.roles;
        });
        if (initial) {
          setSignals(next);
          setMore(page.more);
        } else if (next.length) {
          // 聊天里的缩略画面只留一页。完整历史在用户进入回放时才读。
          if (mode === "inline") {
            setSignals((previous) => [...previous, ...next].slice(-256));
            if (received > 256) setMore(true);
          } else setSignals((previous) => [...previous, ...next]);
          const recent = next.filter((event) => Date.now() - Date.parse(event.at) < 3000);
          if (recent.length) {
            setPulses((previous) => [
              ...previous.filter((e) => Date.now() - Date.parse(e.at) < 1750),
              ...recent,
            ]);
            window.clearTimeout(expire);
            expire = window.setTimeout(() => setPulses([]), 1800);
          }
        }
        return active.current;
      },
      onError: (e) => setError(errorMessage(e)),
    });
    return () => {
      disposed = true;
      request.current++;
      window.clearTimeout(expire);
      reads.dispose();
    };
  }, [id, sessionId, mode]);
  async function older(all = false) {
    let before = signals[0]?.sequence;
    if (loading || !before || !more) return;
    const serial = ++request.current;
    setLoading(true);
    try {
      const pages: AgentSignal[][] = [];
      let page: AgentFlow;
      do {
        page = await invoke<AgentFlow>("agent_flow", { root: id, after: null, before });
        if (serial !== request.current) return;
        pages.push(page.signals);
        before = page.signals[0]?.sequence;
      } while (all && page.more && before);
      const earlier = pages.reverse().flat();
      setSignals((previous) => [...earlier, ...previous]);
      setMore(page.more);
      setError("");
    } catch (e) {
      if (serial === request.current) setError(errorMessage(e));
    } finally {
      if (serial === request.current) setLoading(false);
    }
  }
  return { signals, waiting, roles, pulses, more, loading, error, older };
}
