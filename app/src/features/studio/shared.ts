import { invoke } from "@tauri-apps/api/core";
import type {
  StudioAction,
  StudioQuery,
  StudioReceipt,
  StudioResult,
  StudioVersion,
} from "../../generated/contracts";
import { currentLocale, tr } from "../../i18n.ts";

export function readStudio(sessionId: string, query: StudioQuery) {
  return invoke<StudioResult>("studio_read", { sessionId, query });
}

export type StudioWrite = (action: StudioAction) => Promise<StudioReceipt | undefined>;

export function isSnapshot(v: StudioVersion) {
  return ["checkpoint", "automatic", "safety", "baseline"].includes(v.kind);
}

export function versionName(version: StudioVersion) {
  const date = new Date(version.created).toLocaleString(currentLocale());
  if (version.kind === "safety") return `${tr("还原前")} · ${date}`;
  return version.title || `${tr("共同起点")} · ${date}`;
}

export function versionMeta(v: StudioVersion) {
  const status = {
    running: tr("正在运行"),
    completed: tr("已完成"),
    cancelled: tr("已停止"),
    failed: tr("异常"),
    interrupted: tr("已中断"),
    paused: tr("已暂停"),
    cancelling: tr("正在停止"),
  };
  return [
    v.status
      ? status[v.status]
      : v.error
        ? tr("异常")
        : isSnapshot(v)
          ? tr("只读快照")
          : tr("独立副本"),
    v.tokens !== null ? `${v.tokens.toLocaleString(currentLocale())} tokens` : "",
    v.elapsedMs !== null ? `${(v.elapsedMs / 1000).toFixed(1)} s` : "",
    v.partial ? tr("部分统计") : "",
    new Date(v.created).toLocaleString(currentLocale()),
  ]
    .filter(Boolean)
    .join("  ·  ");
}
