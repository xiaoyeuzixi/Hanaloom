import { readFile } from "node:fs/promises";

export const name = "hanaloom-prompt-images";
export const inject = ["attachments"];

// 只替换本次 headless 调用的随机占位消息。其他成员和后续工具消息保留各自的内容。
export function apply(ctx, { marker }) {
  ctx.on("agent/pre-step", async (_step, next) => {
    const decision = await next();
    if (decision.kind === "reject") return decision;
    const index = decision.messages.findIndex(
      (message) => message.source?.kind === "user" && message.content.some(
        (block) => block.type === "text" && block.text.trim() === marker,
      ),
    );
    if (index < 0) return decision;
    const encoded = await readFile(new URL("./prompt-parts.json", import.meta.url), "utf8");
    const content = await ctx.attachments.admitPromptContent(JSON.parse(encoded));
    const messages = decision.messages.slice();
    messages[index] = { ...messages[index], content };
    return { ...decision, messages };
  });
  ctx.provide("hanaloomPromptImages", true);
}
