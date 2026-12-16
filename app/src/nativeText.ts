import { currentLocale } from "./i18n.ts";
import catalog from "./native.en.json" with { type: "json" };

function lookup(message: string) {
  return Object.hasOwn(catalog, message) ? catalog[message as keyof typeof catalog] : message;
}

function statusPart(part: string) {
  const exact = lookup(part);
  if (exact !== part) return exact;
  // 只有已知工具才有这些状态前后缀，第三方返回值和文件名保持原文。
  const action = part.replace(/^正在/, "").replace(/失败$/, "").replace(/…$/, "");
  if (action === part || !Object.hasOwn(catalog, action)) return part;
  return `${lookup(action)}${part.endsWith("失败") ? " · Failed" : part.endsWith("…") ? "…" : ""}`;
}

// 仅用于 Hanaloom 生成的状态、操作名和错误。原始回执仍用于判断失败、重试和导出。
export function nativeText(text: string): string {
  if (!text || currentLocale() !== "en" || !/\p{Script=Han}/u.test(text)) return text;
  const exact = lookup(text);
  if (exact !== text) return exact;
  const message = text
    .replace(/^已创建团队 · (\d+) 人，尚未启动$/, "Team created · $1 members · Not started")
    .replace(/^已发起任务 · 已选 (\d+) 人$/, "Task started · $1 selected")
    .replace(/^已查看团队 · (\d+) 人运行中$/, "Checked team · $1 active")
    .replace(/^已唤醒 (.+) · (\d+\/\d+)$/, "Woke $1 · $2")
    .replace(/^已收到 (\d+) 条协作消息$/, "Team messages received · $1")
    .replace(
      /^已收到 (\d+) 条讨论发言，成员仍在进行中$/,
      "Discussion messages received · $1 · Still running",
    )
    .replace(/^已收到 (\d+) 人的交付$/, "Results received · $1")
    .replace(
      /^已交付 (\d+) 人 · (\d+) 人未完成 · (\d+) 人进行中$/,
      "Delivered $1 · Incomplete $2 · Active $3",
    )
    .replace(/^已交付 (\d+) 人 · (\d+) 人进行中$/, "Delivered $1 · Active $2")
    .replace(/^([\w-]+) 参数需修正$/, "Check the arguments for $1")
    .replace(/^当前运行名额已满（(\d+)），请稍后再试。$/, "All $1 slots are busy. Try again later.")
    .replace(/^可更新至 (.+)$/, "Update available · $1")
    .replace(
      /^当前版本尚未适配，可安装兼容版本 (.+)。$/,
      "This version isn’t supported yet. Install compatible version $1.",
    )
    .replace(
      /^已是最新兼容版本。上游 (.+) 尚未适配。$/,
      "You have the latest compatible version. Upstream version $1 isn’t supported yet.",
    )
    .replace(/^更新请求返回 HTTP (\d+)。$/, "The update request returned HTTP $1.")
    .replace(/^已识别 (\d+) 个登录账号。$/, "Signed-in accounts found · $1")
    .replace(
      /^(.+) 超过单张 8 MiB，请选择较小的图片。$/,
      "$1 exceeds 8 MiB. Choose a smaller image.",
    )
    .replace(/^无法读取图片 (.+)，请重新选择。$/, "Couldn’t read image $1. Choose it again.")
    .replace(
      /^「(.+)」的原模型服务已移除，请重新选择模型。$/,
      "The original service for “$1” was removed. Select a model again.",
    )
    .replace(
      /^「(.+)」合并后的提示词超过 12,000 字。$/,
      "Combined instructions for “$1” exceed 12,000 characters.",
    )
    .replace(/^请使用 \.(md|json) 扩展名保存文档。$/, "Save the document with the .$1 extension.")
    .replace(/^请选择本机 (Markdown|JSON) 文件。$/, "Select a local $1 file.")
    .replace(
      /^未能写入 (Markdown|JSON) 文件，请检查保存位置和写入权限。$/,
      "Couldn’t write the $1 file. Check the destination and write permissions.",
    )
    .replace(/^已渲染项目并保存截图 · /, "Rendered project and saved screenshot · ")
    .replace(/^正在暂停讨论。/, "Pausing discussion. ")
    .replace(/^讨论已暂停。/, "Discussion paused. ")
    .replace(/^Agent 调用失败。/, "Agent request failed. ")
    .replace(/^Agent 未完成：/, "Agent did not finish. ")
    .replace(
      /连续 5 分钟没有新进展，团队还没定下(推荐方案|执行方案)。请补充关键取舍后继续。$/,
      "No progress for 5 minutes. The team hasn’t agreed on a plan. Clarify the key trade-offs to continue.",
    )
    .replace(
      /连续 5 分钟未能解决分歧。(.+)尚未认可，请查看具体意见。$/,
      "The disagreement has been unresolved for 5 minutes. Review the objections from $1.",
    )
    .replace(
      /连续 5 分钟没有新进展。(.+)尚未确认当前方案。$/,
      "No progress for 5 minutes. Still waiting for approval from $1.",
    )
    .replace(
      /(尚未表态便离开|连接中断|运行中断)，90 秒内未能重新加入。$/,
      " did not rejoin within 90 seconds.",
    )
    .replace(/ 已停止，无法完成全员复核。$/, " stopped. The team review cannot finish.")
    .replace(
      / 已用完 (\d+) 次唤醒机会，仍无法完成复核。$/,
      " used all $1 wake attempts. Review is still incomplete.",
    )
    .replace(
      / 运行失败，无法由队友唤醒。请查看成员详情。$/,
      " failed and cannot be woken by a teammate. Check member details.",
    )
    .replace(/；等待 Agent 下一步…$/, " · Waiting for the agent…")
    .replace(/；还有 (\d+) 项工具在执行$/, " · $1 tools still running")
    .replace(/（(\d+) 项工具执行中）$/, " · $1 tools running")
    .replace(/^正在调用 (.+) · (.+)$/, "Calling $1 · $2")
    .replace(/ · 执行成功(?= · |$)/, " · Succeeded")
    .replace(/ · 步骤结束(?= · |$)/, " · Step finished")
    .replace(/ · 已转入后台运行(?= · |$)/, " · Running in the background")
    .replace(/ · 退出码 (-?\d+)/, " · Exit code $1")
    .replace(/ · Windows 异常退出码 /, " · Windows exception code ")
    .replace(/ · 命令被中断/, " · Command interrupted")
    .replace(/将在 ([\d.]+) 秒后重连 · /, " · Reconnecting in $1 s · ")
    .replace(/已重连 (\d+\/\d+) 次。$/, "Reconnected $1 times.");
  return message.split(" · ").map(statusPart).join(" · ");
}
