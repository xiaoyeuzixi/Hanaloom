import type {
  Member,
  ModelEntry,
  NativeProfile,
  Provider,
  RuntimeEntry,
  ToolModels,
} from "../../generated/contracts";

export type ModelGroup = {
  id: string;
  name: string;
  models: ModelEntry[];
  provider?: Provider;
  profile?: NativeProfile;
};

// 原工具模型只能由原工具使用；仅手动服务接受分配，旧绑定也不能绕过。
export function modelGroups(
  runtime: string,
  profiles: NativeProfile[],
  providers: Provider[],
  bindings: ToolModels[],
): ModelGroup[] {
  const groups: ModelGroup[] = profiles
    .filter((p) => p.runtimeId === runtime)
    .map((profile) => {
      const provider = providers.find(
        (p) => p.credential.kind === "native" && p.credential.id === profile.id,
      );
      const models = new Map(
        (provider?.models ?? []).filter((m) => m.source === "native").map((m) => [m.id, m]),
      );
      for (const model of profile.models) {
        // model/list 有能力声明时保留它；配置文件仍可补充自定义型号。
        if (!models.has(model.id)) models.set(model.id, model);
      }
      return {
        id: profile.id,
        name: profile.name,
        models: [...models.values()],
        profile,
        provider,
      };
    });
  const assigned = bindings.find((b) => b.runtimeId === runtime)?.providerIds ?? [];
  for (const provider of providers.filter(
    (p) => p.source === "manual" && p.credential.kind !== "native" && assigned.includes(p.id),
  )) {
    const own = groups.find((g) => g.provider?.id === provider.id);
    const models = provider.models.filter((m) => !own?.models.some((v) => v.id === m.id));
    if (models.length || !own)
      groups.push({ id: provider.id, name: provider.name, models, provider });
  }
  return groups;
}

// 只有相同的服务和型号可以跨工具沿用。切换工具不能重选另一个付费连接。
export function selectRuntime(
  runtime: string,
  providers: Provider[],
  bindings: ToolModels[],
  previous?: Pick<Member, "runtime" | "model" | "nativeModel">,
): Pick<Member, "runtime" | "model" | "nativeModel"> {
  if (previous?.runtime === runtime) {
    return { runtime, model: previous.model, nativeModel: previous.nativeModel };
  }
  const choices = modelGroups(runtime, [], providers, bindings).flatMap((group) =>
    group.models.map((m) => ({ providerId: group.id, modelId: m.id })),
  );
  const model = previous?.model
    ? choices.find(
        (m) => m.providerId === previous.model?.providerId && m.modelId === previous.model.modelId,
      )
    : !previous?.nativeModel && choices.length === 1
      ? choices[0]
      : null;
  return { runtime, model: model ?? null, nativeModel: null };
}

// 新会话、新任务、团队统一使用实际的目录。多个可选模型时保留选择权。
export function initialAgent(
  runtimes: RuntimeEntry[],
  profiles: NativeProfile[],
  providers: Provider[],
  bindings: ToolModels[],
  busy: Set<string>,
): Pick<Member, "runtime" | "model" | "nativeModel"> {
  const available = runtimes.filter((r) => !busy.has(r.id));
  const runnable = available.filter(
    (r) => r.runnable && r.projectPermissions.includes("workspace"),
  );
  for (const { id } of runnable) {
    const choice = selectRuntime(id, providers, bindings);
    if (choice.model || modelGroups(id, [], providers, bindings).some((g) => g.models.length)) {
      return choice;
    }
  }
  for (const { id } of runnable) {
    const current = profiles.find((p) => p.runtimeId === id && p.importable && p.model);
    if (current?.model) {
      return {
        runtime: id,
        model: null,
        nativeModel: { runtimeId: id, profileId: current.id, modelId: current.model },
      };
    }
  }
  return {
    runtime: (runnable[0] ?? available.find((r) => r.runnable) ?? available[0])?.id ?? "",
    model: null,
    nativeModel: null,
  };
}
