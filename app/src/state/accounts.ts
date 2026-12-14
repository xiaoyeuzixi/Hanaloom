import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import type { AccountRow, NativeProfile } from "../generated/contracts";
import { tr } from "../i18n.ts";
import { errorMessage, native } from "./useApplication";

export function useAccounts(configKey: string, onError: (text: string) => void) {
  const [rows, setRows] = useState<AccountRow[]>([]);
  const latest = useRef(0);
  const reload = useCallback(async () => {
    const request = ++latest.current;
    try {
      const next = await invoke<AccountRow[]>("accounts_list");
      if (request === latest.current) setRows(next);
    } catch (error) {
      if (request === latest.current) onError(errorMessage(error));
    }
  }, [onError]);
  useEffect(() => {
    if (!native || !configKey) return;
    const unlisten = listen("accounts-changed", reload);
    void reload();
    return () => {
      latest.current++;
      void unlisten.then((remove) => remove());
    };
  }, [configKey, reload]);
  return rows;
}

export function loginProfiles(rows: AccountRow[]): NativeProfile[] {
  return rows.flatMap((row) => {
    if (!row.id.startsWith("codex:login:") || !row.quota?.models.length) return [];
    return [
      {
        id: row.id,
        name: row.name,
        runtimeId: "codex",
        presetMatches: row.presetMatches,
        model: null,
        models: row.quota.models,
        protocol: "openAiResponses" as const,
        importable: false,
        note: tr("使用此账号的工具登录。"),
      },
    ];
  });
}
