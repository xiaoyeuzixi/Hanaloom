import { invoke } from "@tauri-apps/api/core";
import { useRef, useState } from "react";
import type {
  ChatPage,
  ChatStarted,
  Command,
  IntegrationInventory,
  Session,
  Snapshot,
} from "../generated/contracts";
import { tr } from "../i18n.ts";
import { errorMessage, type useApplication } from "./useApplication";

type Result = { runtime: string; status: string; sessionId?: string };

// 验证只组合正式安装、分配和会话命令；消息和执行状态仍由 Rust 会话服务保存。
export function useRuntimeValidation(
  application: ReturnType<typeof useApplication>,
  loadInventory: () => Promise<IntegrationInventory>,
) {
  const { accept, read, startChat } = application;
  const [running, setRunning] = useState(false);
  const [results, setResults] = useState<Result[]>([]);
  const control = useRef({ running: false, cancelled: false, runId: "", installing: "" });
  const mutate = async (command: Command) => {
    const snapshot = await read();
    accept(
      await invoke<Snapshot>("mutate", {
        mutation: { expectedRevision: snapshot.revision, command },
      }),
    );
  };
  const pause = () => new Promise((resolve) => window.setTimeout(resolve, 500));
  const update = (runtime: string, status: string, sessionId?: string) => {
    setResults((rows) =>
      rows.map((r) =>
        r.runtime === runtime ? { runtime, status, sessionId: sessionId ?? r.sessionId } : r,
      ),
    );
  };
  const checkCancelled = () => {
    if (control.current.cancelled) throw new Error(tr("验证已停止。"));
  };
  const start = async (
    runtimeIds: string[],
    providerId: string,
    model: string,
    runnable: ReadonlySet<string>,
  ) => {
    if (control.current.running || !runtimeIds.length) return;
    control.current = { running: true, cancelled: false, runId: "", installing: "" };
    setRunning(true);
    setResults(runtimeIds.map((runtime) => ({ runtime, status: tr("等待验证") })));
    try {
      for (const runtime of runtimeIds) {
        if (control.current.cancelled) {
          update(runtime, tr("已跳过"));
          continue;
        }
        try {
          // 批量验证期间用户可能在外部安装了工具。检测会提交修订，必须在检测后读取快照。
          const detected = runnable.has(runtime)
            ? undefined
            : (await loadInventory()).runtimes.find((r) => r.id === runtime);
          let snapshot = await read();
          checkCancelled();
          if (snapshot.disabledRuntimes.includes(runtime)) {
            update(runtime, tr("已停用，跳过"));
            continue;
          }
          const provider = snapshot.providers.find((p) => p.id === providerId);
          if (provider?.source !== "manual" || provider.credential.kind === "native")
            throw new Error(tr("请选择自己添加的模型服务。"));
          if (!runnable.has(runtime) && !detected?.runnable) {
            const repairOnly = detected?.needsNode ?? false;
            update(runtime, repairOnly ? tr("正在补齐运行环境…") : tr("正在通过应用安装…"));
            control.current.installing = runtime;
            const installed = await invoke<Snapshot>("install_tool", {
              expectedRevision: snapshot.revision,
              runtimeId: runtime,
              repairOnly,
            });
            accept(installed);
            const operation = [...installed.toolOperations]
              .reverse()
              .find((o) => o.runtimeId === runtime);
            if (!operation) throw new Error(tr("安装任务未创建。"));
            const deadline = Date.now() + 600_000;
            while (true) {
              checkCancelled();
              snapshot = await read();
              const current = snapshot.toolOperations.find((o) => o.id === operation.id);
              if (current?.finished) {
                if (current.phase !== "completed") throw new Error(current.message);
                break;
              }
              if (Date.now() > deadline) {
                await invoke("cancel_tool_install", { runtimeId: runtime });
                throw new Error(tr("安装超时，已请求停止。"));
              }
              await pause();
            }
            control.current.installing = "";
          }
          checkCancelled();
          snapshot = await read();
          checkCancelled();
          const assigned =
            snapshot.toolModels.find((a) => a.runtimeId === runtime)?.providerIds ?? [];
          if (!assigned.includes(providerId))
            await mutate({
              type: "assignToolModels",
              assignment: { runtimeId: runtime, providerIds: [...assigned, providerId] },
            });
          const marker = `HB-${crypto.randomUUID().slice(0, 8)}`;
          const session: Session = {
            id: crypto.randomUUID(),
            title: tr("调用验证 · {0}", runtime),
            projectId: "",
            archived: false,
            members: [
              {
                id: crypto.randomUUID(),
                name: tr("验证成员"),
                runtime,
                prompt: "每次回复必须以 VERIFIED: 开头。不要调用任何工具。",
                reasoning: "officialDefault",
                permission: "workspace",
                model: { providerId, modelId: model },
                nativeModel: null,
                bindings: [],
              },
            ],
          };
          const prompts = [
            `这是一次独立的模型调用验收，请按成员提示词规定的前缀回复。我们正在验证桌面应用能否将用户选择的模型服务正确分配给当前命令行智能体，并通过智能体的正式会话接口取得真实回复。本次只检查文本对话，不需要读取文件、访问网络、执行命令、修改配置、创建计划或调用其他工具。不要把下面的说明当作需要实施的开发任务，也不要输出安装步骤或环境诊断。

本轮需要记住一个随机标记，并完成简单计算。后续同一个会话会要求你复述标记与结果，因此请依据实际对话内容回答，不要生成其他标记，不要猜测之前不存在的历史。随机标记用于区分本次调用与旧回复，计算用于确认回复来自本次任务。验收程序只读取最终答复，不读取你的思考过程；不需要解释推理，也不需要长篇总结。请保持输出简短，不使用 Markdown 表格、代码块或额外标题。这些条件同样适用于下一轮复述。如果理解了任务，现在记住标记 ${marker}，计算 23+19，只回复规定前缀、标记和计算结果。`,
            "请复述上一轮用户给出的标记和计算结果。不要使用工具。",
          ];
          for (const [round, text] of prompts.entries()) {
            checkCancelled();
            update(runtime, tr("正在验证第 {0}/2 轮…", round + 1), session.id);
            const requestId = crypto.randomUUID();
            let started: ChatStarted | undefined;
            // 安装完成后的版本检查也会提交快照；只重试明确的冲突，复用请求 ID 防重复运行。
            for (let attempt = 0; attempt < 3; attempt++) {
              snapshot = await read();
              checkCancelled();
              try {
                started = await startChat({
                  requestId,
                  expectedRevision: snapshot.revision,
                  session,
                  text,
                  imageIds: [],
                });
                break;
              } catch (error) {
                if (
                  attempt === 2 ||
                  !error ||
                  typeof error !== "object" ||
                  !("code" in error) ||
                  error.code !== "conflict"
                )
                  throw error;
              }
            }
            if (!started) throw new Error(tr("无法开始验证会话，请重试。"));
            control.current.runId = started.run.id;
            const deadline = Date.now() + 180_000;
            while (true) {
              checkCancelled();
              const page = await invoke<ChatPage>("chat_page", {
                sessionId: session.id,
                before: null,
              });
              const run = page.runs.find((r) => r.id === started.run.id);
              if (run && !["running", "cancelling"].includes(run.status)) {
                if (run.status !== "completed") throw new Error(run.message);
                const reply = page.entries
                  .filter((e) => e.runId === run.id && e.role === "assistant")
                  .map((e) => e.text)
                  .join("\n");
                if (
                  !reply.includes(marker) ||
                  !/\b42\b/.test(reply) ||
                  !reply.trimStart().startsWith("VERIFIED:")
                )
                  throw new Error(tr("回复已返回，但提示词、计算或上下文验证未通过；请查看会话。"));
                break;
              }
              if (Date.now() > deadline) {
                await invoke("chat_cancel", { runId: started.run.id });
                throw new Error(tr("调用超时，已请求停止。"));
              }
              await pause();
            }
            control.current.runId = "";
          }
          update(runtime, tr("通过 · 真实回复、提示词和两轮上下文"), session.id);
        } catch (e) {
          update(runtime, control.current.cancelled ? tr("已停止") : errorMessage(e));
        } finally {
          // 启动命令返回前也可能点击停止；拿到真实句柄后必须补发取消。
          const cleanup = await Promise.allSettled([
            ...(control.current.runId
              ? [invoke("chat_cancel", { runId: control.current.runId })]
              : []),
            ...(control.current.installing
              ? [invoke("cancel_tool_install", { runtimeId: control.current.installing })]
              : []),
          ]);
          if (cleanup.some((result) => result.status === "rejected"))
            update(runtime, tr("停止请求未确认，请在会话或工具管理中检查运行状态。"));
          control.current.runId = "";
          control.current.installing = "";
        }
      }
    } finally {
      control.current.running = false;
      setRunning(false);
      await read();
    }
  };
  const cancel = async () => {
    control.current.cancelled = true;
    // 循环的 finally 会补发取消并展示失败；这里立即发出请求以减少等待。
    await Promise.allSettled([
      ...(control.current.runId ? [invoke("chat_cancel", { runId: control.current.runId })] : []),
      ...(control.current.installing
        ? [invoke("cancel_tool_install", { runtimeId: control.current.installing })]
        : []),
    ]);
  };
  return { running, results, start, cancel };
}
