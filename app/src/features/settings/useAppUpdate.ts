import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import type { AppUpdateAction, AppUpdateSnapshot } from "../../generated/contracts";
import { errorMessage, native } from "../../state/useApplication";

export function useAppUpdate() {
  const [state, setState] = useState<AppUpdateSnapshot>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);

  useEffect(() => {
    if (!native || __MACOS__) return;
    let alive = true;
    const listener = listen<AppUpdateSnapshot>("app-update-changed", ({ payload }) => {
      if (alive) setState((current) => newer(current, payload));
    });
    void listener
      .then(() => invoke<AppUpdateSnapshot>("app_update", { action: { action: "inspect" } }))
      .then((result) => {
        if (alive) setState((current) => newer(current, result));
      })
      .catch((cause) => {
        if (alive) setError(errorMessage(cause));
      });
    return () => {
      alive = false;
      void listener.then((off) => off()).catch(() => undefined);
    };
  }, []);

  async function run(action: AppUpdateAction) {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setError("");
    try {
      const result = await invoke<AppUpdateSnapshot>("app_update", { action });
      setState((current) => newer(current, result));
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  return { state, run, error, setError, busy };
}

function newer(current: AppUpdateSnapshot | undefined, next: AppUpdateSnapshot) {
  return current && current.sequence >= next.sequence ? current : next;
}

export type AppUpdateControl = ReturnType<typeof useAppUpdate>;
