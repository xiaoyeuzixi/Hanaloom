import assert from "node:assert/strict";
import test from "node:test";
import { initialAgent, modelGroups, selectRuntime } from "../app/src/features/team/modelChoices.ts";

const model = (id, source = "native") => ({ id, name: id, source, capabilities: {} });
const profiles = [
  { id: "codex:current", runtimeId: "codex", name: "Codex", models: [model("configured")] },
  {
    id: "deepSeekHarness:current",
    runtimeId: "deepSeekHarness",
    name: "Harness",
    models: [model("harness-custom")],
  },
];
const providers = [
  {
    id: "native",
    name: "Codex 本机",
    credential: { kind: "native", id: "codex:current" },
    models: [model("configured"), model("tool-catalog"), model("api-only", "api")],
  },
  {
    id: "custom",
    source: "manual",
    name: "自定义服务",
    credential: { kind: "vault", id: "fixture" },
    models: [model("custom-alias", "manual")],
  },
];
const ids = (groups) => groups.flatMap((g) => g.models.map((m) => m.id));

test("切换 CLI 时保留同一服务和型号，不能因另一服务存在同名模型而切换付费连接", () => {
  const all = [...providers, { ...providers[1], id: "another" }];
  const previous = {
    runtime: "a",
    model: { providerId: "custom", modelId: "custom-alias" },
    nativeModel: null,
  };
  const bindings = [{ runtimeId: "b", providerIds: ["custom", "another"] }];
  assert.deepEqual(selectRuntime("b", all, bindings, previous).model, previous.model);
  assert.equal(
    selectRuntime("b", all, [{ runtimeId: "b", providerIds: ["another"] }], previous).model,
    null,
  );
  const current = [{ ...profiles[0], runtimeId: "b", model: "configured", importable: true }];
  const runtimes = [{ id: "b", runnable: true, projectPermissions: ["workspace"] }];
  assert.deepEqual(initialAgent(runtimes, current, all, bindings, new Set()), {
    runtime: "b",
    model: null,
    nativeModel: null,
  });
  assert.equal(
    initialAgent(runtimes, current, all, [], new Set()).nativeModel.modelId,
    "configured",
  );
});

test("新增 CLI 的启动选择只看运行目录、实际可用性和模型分配", () => {
  const catalog = ["unconfigured", "busy", "newCli"].map((id) => ({
    id,
    runnable: true,
    projectPermissions: ["workspace"],
  }));
  const bindings = ["busy", "newCli"].map((runtimeId) => ({ runtimeId, providerIds: ["custom"] }));
  assert.deepEqual(initialAgent(catalog, [], providers, bindings, new Set(["busy"])), {
    runtime: "newCli",
    model: { providerId: "custom", modelId: "custom-alias" },
    nativeModel: null,
  });
  assert.equal(initialAgent([], [], providers, bindings, new Set()).runtime, "");
});

test("原生工具目录不混入接口全量目录或其他工具的自定义型号", () => {
  assert.deepEqual(ids(modelGroups("codex", profiles, providers, [])), [
    "configured",
    "tool-catalog",
  ]);
  assert.deepEqual(ids(modelGroups("deepSeekHarness", profiles, providers, [])), [
    "harness-custom",
  ]);
});
test("设置中分配后出现，撤销分配后消失，并且不按品牌过滤别名", () => {
  const bindings = [{ runtimeId: "codex", providerIds: ["custom", "native"] }];
  assert.deepEqual(ids(modelGroups("codex", profiles, providers, bindings)), [
    "configured",
    "tool-catalog",
    "custom-alias",
  ]);
  assert.deepEqual(ids(modelGroups("deepSeekHarness", profiles, providers, bindings)), [
    "harness-custom",
  ]);
  assert.deepEqual(ids(modelGroups("codex", profiles, providers, [])), [
    "configured",
    "tool-catalog",
  ]);
});

test("旧绑定或外部入口不能把工具已有模型共享到其他 Agent", () => {
  const bindings = [{ runtimeId: "deepSeekHarness", providerIds: ["native", "custom"] }];
  assert.deepEqual(ids(modelGroups("deepSeekHarness", profiles, providers, bindings)), [
    "harness-custom",
    "custom-alias",
  ]);
});
