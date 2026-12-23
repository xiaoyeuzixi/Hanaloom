import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { initialAgent } from "../features/team/modelChoices";
import {
  type Command,
  type IntegrationInventory,
  presetVersion,
  reasoningPresets,
  type Snapshot,
} from "../generated/contracts";
import { tr } from "../i18n.ts";
import { loginProfiles, useAccounts } from "./accounts";
import type { PresetIndex } from "./modelPresets";
import { useRuntimeValidation } from "./runtimeValidation";
import { errorMessage, native, type useApplication } from "./useApplication";

export function useIntegrationState(application: ReturnType<typeof useApplication>) {
  const { snapshot, accept, startChat } = application;
  const [inventory, setInventory] = useState<IntegrationInventory>({
    runtimes: [],
    profiles: [],
    warnings: [],
  });
  const [working, setWorking] = useState("");
  const [modelDraft, setModelDraft] = useState(false);
  const [feedback, setFeedback] = useState("");
  const [presetIndex, setPresetIndex] = useState<{ key: string; matches: PresetIndex }>();
  const catalogVersion = snapshot?.presetCatalog?.version ?? presetVersion;
  const presetKey =
    snapshot &&
    JSON.stringify([
      catalogVersion,
      snapshot.providers.map((p) => [p.id, p.baseUrl, p.protocol, p.models.map((m) => m.id)]),
      snapshot.modelSettings.map((s) => [
        s.providerId,
        s.modelId,
        s.presetId,
        s.matchPrefixAliases,
      ]),
    ]);
  useEffect(() => {
    if (!native || !presetKey) return;
    let active = true;
    void invoke<PresetIndex>("model_preset_matches")
      .then((matches) => {
        if (active) setPresetIndex({ key: presetKey, matches });
      })
      .catch((e: unknown) => {
        if (active) setFeedback(errorMessage(e));
      });
    return () => {
      active = false;
    };
  }, [presetKey]);
  const pending = useRef(false);
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  const [toolCheckRunning, setToolCheckRunning] = useState(false);
  useEffect(() => {
    if (!native) return;
    let active = true;
    let sequence = 0;
    const refresh = () => {
      const request = ++sequence;
      return invoke<boolean>("tool_updates_checking").then((running) => {
        if (active && request === sequence) setToolCheckRunning(running);
      });
    };
    const subscription = listen("tool-update-check-changed", () => {
      void refresh().catch((error: unknown) => {
        if (active) setFeedback(errorMessage(error));
      });
    });
    void subscription.then(refresh).catch((error: unknown) => {
      if (active) setFeedback(errorMessage(error));
    });
    return () => {
      active = false;
      void subscription.then(
        (unlisten) => unlisten(),
        () => {},
      );
    };
  }, []);
  const checking = useRef(false);
  const queuedCheck = useRef<boolean | null>(null);
  const current = useRef(snapshot);
  current.current = snapshot;
  const run = useCallback(
    async <T,>(label: string, operation: () => Promise<T>): Promise<T | null> => {
      if (pending.current) return null;
      if (!native) {
        setFeedback(tr("请在桌面应用中配置模型服务。"));
        return null;
      }
      pending.current = true;
      setWorking(label);
      setFeedback("");
      try {
        return await operation();
      } catch (error) {
        setFeedback(errorMessage(error));
        return null;
      } finally {
        pending.current = false;
        setWorking("");
      }
    },
    [],
  );
  const installationKey =
    snapshot &&
    JSON.stringify([
      catalogVersion,
      snapshot.installations.map((i) => [i.runtimeId, i.version, i.entry]),
      snapshot.localInstallations.map((i) => [i.runtimeId, i.version, i.entry]),
      snapshot.toolOperations.filter((o) => o.phase === "completed").map((o) => o.id),
      snapshot.providers.flatMap((p) =>
        p.credential.kind === "native" ? [[p.credential.id, p.name, p.baseUrl, p.protocol]] : [],
      ),
    ]);
  const inventoryKey = useRef(installationKey);
  inventoryKey.current = installationKey;
  const loading = useRef<{ key: string | null; task: Promise<IntegrationInventory> } | null>(null);
  const loadInventory = useCallback(() => {
    const key = inventoryKey.current;
    const pending = loading.current;
    if (pending?.key === key) return pending.task;
    // 同一份配置只查一次。安装记录变化时串行补查，旧结果不能覆盖新目录。
    const read = () => invoke<IntegrationInventory>("integration_inventory");
    const task = (pending ? pending.task.then(read, read) : read())
      .then((next) => {
        if (loading.current?.task === task) setInventory(next);
        return next;
      })
      .finally(() => {
        if (loading.current?.task === task) loading.current = null;
      });
    loading.current = { key, task };
    return task;
  }, []);
  const scan = useCallback(() => run(tr("正在检测本机配置…"), loadInventory), [run, loadInventory]);
  const refreshInventory = useCallback(() => {
    // 工具安装和外部导入与当前打开的表单独立，目录刷新不能被保存状态吞掉。
    if (native) void loadInventory().catch((e: unknown) => setFeedback(errorMessage(e)));
  }, [loadInventory]);
  useEffect(() => {
    if (installationKey) refreshInventory();
  }, [installationKey, refreshInventory]);
  const checkUpdates = useCallback(
    async (force = false) => {
      if (!native) return;
      if (checking.current) {
        queuedCheck.current = (queuedCheck.current ?? false) || force;
        return;
      }
      checking.current = true;
      setCheckingUpdates(true);
      try {
        let nextForce = force;
        do {
          // 检查期间安装完成或版本变化时补查一次，合并重复请求并保留手动刷新意图。
          queuedCheck.current = null;
          if (nextForce) await loadInventory();
          const next = await invoke<Snapshot>("check_tool_updates", { force: nextForce });
          accept(next);
          nextForce = queuedCheck.current ?? false;
        } while (queuedCheck.current !== null);
      } catch (e) {
        setFeedback(errorMessage(e));
      } finally {
        checking.current = false;
        setCheckingUpdates(false);
      }
    },
    [accept, loadInventory],
  );
  const write = async (command: string, args: Record<string, unknown>, label = tr("正在保存…")) =>
    run(label, async () => {
      if (!current.current) throw new Error(tr("应用状态尚未就绪。"));
      const next = await invoke<Snapshot>(command, {
        ...args,
        expectedRevision: current.current.revision,
      });
      current.current = next;
      accept(next);
      setFeedback(
        command === "discover_models" || command === "refresh_tool_models"
          ? tr("模型列表已更新。")
          : command === "install_tool"
            ? args.repairOnly
              ? tr("正在补齐运行环境…")
              : tr("已开始安装，可在工具列表查看进度。")
            : command === "uninstall_tool"
              ? tr("已开始卸载，可在工具列表查看进度。")
              : tr("已保存。"),
      );
      return next;
    });
  const configure = (command: Command) =>
    run(tr("正在保存…"), async () => {
      if (!current.current) throw new Error(tr("应用状态尚未就绪。"));
      const next = await invoke<Snapshot>("mutate", {
        mutation: { expectedRevision: current.current.revision, command },
      });
      current.current = next;
      accept(next);
      setFeedback(tr("已保存。"));
      return next;
    });
  // 安装记录不证明文件仍然存在；使用 Rust 的实际路径检测结果。
  const runtimes = inventory.runtimes;
  const accountRows = useAccounts(
    snapshot
      ? JSON.stringify([
          snapshot.accounts,
          installationKey,
          snapshot.providers.map((p) => [p.id, p.name, p.baseUrl, p.credential]),
        ])
      : "",
    setFeedback,
  );
  const validation = useRuntimeValidation(application, loadInventory);
  const disabledRuntimes = snapshot?.disabledRuntimes ?? [];
  const runtimeName = (id: string) => {
    const name =
      runtimes.find((r) => r.id === id)?.name ??
      { codex: "Codex", claudeCode: "Claude Code", codeBuddy: "CodeBuddy / WorkBuddy" }[id] ??
      id;
    // 扩展适配器与内置工具拥有不同配置，不能显示为两个无从区分的同名选项。
    return id.startsWith("acp:") ? `${name} · ACP` : name;
  };
  const profiles = [...inventory.profiles, ...loginProfiles(accountRows)];
  const selectableRuntimes = runtimes.filter((r) => !disabledRuntimes.includes(r.id));
  const toolModels = (snapshot?.toolModels ?? []).filter((binding) =>
    runtimes.some((runtime) => runtime.id === binding.runtimeId),
  );
  return {
    revision: snapshot?.revision,
    modelDraft,
    setModelDraft,
    inventory: { ...inventory, profiles },
    initialAgent: initialAgent(
      selectableRuntimes,
      profiles,
      snapshot?.providers ?? [],
      toolModels,
      new Set(snapshot?.toolOperations.filter((op) => !op.finished).map((op) => op.runtimeId)),
    ),
    accountRows,
    accountSettings: snapshot?.accounts,
    validation,
    startChat,
    runtimes,
    selectableRuntimes,
    disabledRuntimes,
    toolUpdates: snapshot?.toolUpdates ?? [],
    checkingUpdates: checkingUpdates || toolCheckRunning,
    checkUpdates,
    runtimeName,
    providers: snapshot?.providers ?? [],
    extensions: snapshot?.extensions ?? [],
    teams: snapshot?.teams ?? [],
    hanaloomTools: snapshot?.desktopTools.hanaloomTools ?? true,
    toolModels,
    modelSettings: snapshot?.modelSettings ?? [],
    catalogEntries: snapshot?.presetCatalog?.presets ?? reasoningPresets,
    presetMatches: presetIndex && presetIndex.key === presetKey ? presetIndex.matches : {},
    configure,
    operations: snapshot?.toolOperations ?? [],
    working,
    feedback,
    setFeedback,
    scan,
    refreshInventory,
    write,
    run,
  };
}

export const IntegrationsContext = createContext<ReturnType<typeof useIntegrationState> | null>(
  null,
);
export function useIntegrations() {
  const value = useContext(IntegrationsContext);
  if (!value) throw new Error(tr("模型服务上下文尚未初始化。"));
  return value;
}

// 切换设置分类时表单仍然挂载，升级重启和退出也要保护其中尚未保存的内容。
export function useModelDraft(dirty: boolean) {
  const { setModelDraft } = useIntegrations();
  // 表单卸载时同步撤销标记，避免紧接着按 Esc 仍被当成有草稿。
  useLayoutEffect(() => {
    setModelDraft(dirty);
    return () => setModelDraft(false);
  }, [dirty, setModelDraft]);
}
