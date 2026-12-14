import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import type { BrowserControlState, DesktopState } from "../../generated/contracts";
import { coalesceReads } from "../../state/coalesceReads";
import { errorMessage } from "../../state/useApplication";

type Controls = { browser_control: BrowserControlState; desktop_control: DesktopState };

// 成员页与所属会话共用控制目标。先订阅再首读，订阅失败时由本地操作补读。
export function useControlState<K extends keyof Controls>(
  command: K,
  session: string,
  enabled: boolean,
) {
  const [state, setState] = useState<{ session: string; value: Controls[K] }>();
  const [error, setError] = useState("");
  const fallback = useRef<() => void>(undefined);
  useEffect(() => {
    if (!session || !enabled) return;
    let active = true;
    let root = session;
    let subscribed = false;
    setError("");
    const reads = coalesceReads(async () => {
      try {
        const value = await invoke<Controls[K]>(command, {
          sessionId: session,
          action: { kind: "state" },
        });
        if (active) {
          root = value.sessionId;
          setState({ session, value });
        }
      } catch (e) {
        if (active) setError(errorMessage(e));
      }
    });
    fallback.current = () => {
      if (!subscribed) void reads.refresh();
    };
    const event = command === "browser_control" ? "browser-page-changed" : "desktop-changed";
    const events = listen<string>(event, ({ payload }) => {
      if (payload === session || payload === root) void reads.refresh();
    });
    void events.then(() => {
      subscribed = true;
      return reads.refresh();
    }, reads.refresh);
    return () => {
      active = false;
      reads.dispose();
      fallback.current = undefined;
      void events.then((off) => off()).catch(() => {});
    };
  }, [command, enabled, session]);

  const execute = useCallback(async (action: () => Promise<unknown>) => {
    const refresh = fallback.current;
    if (!refresh) return;
    setError("");
    try {
      await action();
    } catch (e) {
      if (refresh === fallback.current) setError(errorMessage(e));
    } finally {
      if (refresh === fallback.current) refresh();
    }
  }, []);
  return {
    state: enabled && state?.session === session ? state.value : undefined,
    error: enabled ? error : "",
    execute,
  };
}
