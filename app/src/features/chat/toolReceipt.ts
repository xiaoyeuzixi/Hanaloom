import type { RunTrace } from "../../generated/contracts";

// 历史记录只保存脱敏后的工具回执。只匹配执行器的结束格式，避免把文件名、
// 调用开始、普通进度和 Agent 对失败的描述计入失败步骤。
const receiptEnd = /；(?:等待 Agent 下一步…|还有 [1-9]\d* 项工具在执行)$/u;
const failedResult =
  /失败(?: · 退出码 -?\d+)?(?: · (?:Windows 异常退出码 0x80000003|命令被中断|PowerShell [^；·\r\n]+|操作被拒绝|离线缓存未命中（ENOTCACHED）|找不到文件或程序|域名解析失败|操作超时))?$/u;

export function failedToolStep({ kind, detail }: RunTrace): boolean {
  if (kind !== "tool" || detail.startsWith("正在")) return false;
  if (detail.startsWith("MCP 报告错误 · ")) return true;
  const end = receiptEnd.exec(detail);
  return !!end && failedResult.test(detail.slice(0, end.index));
}
