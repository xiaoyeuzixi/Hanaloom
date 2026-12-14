import { tr } from "../../i18n.ts";
/** 只格式化后端已合并的耗时，长会话的小时数不限于一天。 */
export function usageTime(ms: number | null) {
  if (ms == null) return tr("未记录");
  if (ms > 0 && ms < 1000) return tr("不到 1 秒");
  const seconds = Math.floor(ms / 1000);
  const part = (value: number) => String(value).padStart(2, "0");
  return `${part(Math.floor(seconds / 3600))}:${part(Math.floor(seconds / 60) % 60)}:${part(seconds % 60)}`;
}
