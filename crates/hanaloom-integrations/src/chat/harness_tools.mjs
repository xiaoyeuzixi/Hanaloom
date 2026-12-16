// 原生扩展共用一份 MCP 客户端。只持有本轮令牌，不向命令子进程继续传递。
async function connect(url) {
  const endpoint = new URL(url);
  const token = process.env.HANALOOM_TOOLS_TOKEN;
  delete process.env.HANALOOM_TOOLS_TOKEN;
  if (endpoint.protocol !== "http:" || endpoint.hostname !== "127.0.0.1" || !token) {
    throw new Error("Hanaloom 本轮工具配置无效。");
  }
  let sequence = 0;
  async function request(method, params, signal) {
    const response = await fetch(endpoint, {
      method: "POST",
      redirect: "error",
      signal,
      headers: {
        authorization: `Bearer ${token}`,
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: ++sequence, method, params }),
    });
    if (!response.ok) throw new Error(`Hanaloom 工具服务返回 ${response.status}。`);
    const reply = await response.json();
    if (reply.error) throw new Error(reply.error.message);
    return reply.result;
  }
  const startup = AbortSignal.timeout(10000);
  await request("initialize", {
    protocolVersion: "2025-06-18",
    clientInfo: { name: "hanaloom-tools", version: "1" },
    capabilities: {},
  }, startup);
  const { tools } = await request("tools/list", {}, startup);
  return { tools, request };
}

// Harness 通过命名导出加载扩展。
export const name = "hanaloom-tools";
export const inject = ["tools", "attachments"];
export async function apply(ctx, { url }) {
  const { tools, request } = await connect(url);
  for (const tool of tools) {
    ctx.tools.register({
      // 其他插件也会向同一个工具表注册。模型看到独立名称，回传使用 MCP 原名。
      name: `hanaloom__${tool.name}`,
      description: tool.description,
      parameters: tool.inputSchema,
      output: {
        schema: { type: "string" },
        render(_args, value) {
          return JSON.parse(value);
        },
      },
      async execute(args, exec) {
        const result = await request("tools/call", { name: tool.name, arguments: args }, exec.signal);
        if (result.isError) throw new Error(result.content[0]?.text || "Hanaloom 工具执行失败。");
        const parts = result.content.map((block) =>
          block.type === "image"
            ? { type: "image", mediaType: block.mimeType, data: block.data }
            : { type: "text", text: block.text },
        );
        // Harness 的工具记录只能存附件引用。渲染是同步的，必须在这里先接收预览图。
        return JSON.stringify(
          parts.some((part) => part.type === "image")
            ? await ctx.attachments.admitPromptContent(parts)
            : parts,
        );
      },
    });
  }
  ctx.provide("hanaloomTools", true);
}

// Pi 兼容的扩展入口。工具按 CLI 的正常生命周期注册与取消。
export async function register(api) {
  const { tools, request } = await connect(process.env.HANALOOM_TOOLS_URL);
  for (const tool of tools) {
    api.registerTool({
      name: `hanaloom__${tool.name}`,
      label: tool.name,
      description: tool.description,
      parameters: tool.inputSchema,
      async execute(_id, args, signal) {
        const result = await request("tools/call", { name: tool.name, arguments: args }, signal);
        if (result.isError) throw new Error(result.content[0]?.text || "Hanaloom 工具执行失败。");
        const content = result.content.map((block) =>
          block.type === "image"
            ? { type: "image", mimeType: block.mimeType, data: block.data }
            : { type: "text", text: block.text },
        );
        return { content, details: {} };
      },
    });
  }
}
