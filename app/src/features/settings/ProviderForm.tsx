import { invoke } from "@tauri-apps/api/core";
import { useRef, useState } from "react";
import type {
  ApiProtocol,
  ModelEntry,
  Provider,
  SaveProviderInput,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations, useModelDraft } from "../../state/integrations";
import { errorMessage } from "../../state/useApplication";
import { AgentAssignments } from "./AgentAssignments";
import { ProviderModels } from "./ProviderModels";

export const protocolNames: Record<ApiProtocol, string> = {
  get openAiChat() {
    return tr("OpenAI 兼容 · Chat Completions");
  },
  openAiResponses: "OpenAI · Responses",
  anthropic: "Anthropic · Messages",
  gemini: "Google Gemini",
};

export function ProviderForm({
  provider,
  onDone,
}: {
  provider?: Provider;
  onDone: (id?: string) => void;
}) {
  const { write, working, providers, toolModels, revision, setFeedback } = useIntegrations();
  const assigned = toolModels
    .filter((b) => provider && b.providerIds.includes(provider.id))
    .map((b) => b.runtimeId)
    .sort();
  const [initial] = useState<SaveProviderInput>(() => ({
    id: provider?.id ?? crypto.randomUUID(),
    name: provider?.name ?? "",
    baseUrl: provider?.baseUrl ?? "",
    protocol: provider?.protocol ?? "openAiChat",
    apiKey: "",
    noAuth: provider?.credential.kind === "none",
    authKind: provider?.authKind ?? "apiKey",
    runtimeIds: assigned,
    models: [],
  }));
  const [value, setValue] = useState(initial);
  const [catalog, setCatalog] = useState<ModelEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [failure, setFailure] = useState("");
  const [manual, setManual] = useState<string | null>(null);
  const sequence = useRef(0);
  const conflict =
    !!provider &&
    (JSON.stringify(providers.find((p) => p.id === provider.id)) !== JSON.stringify(provider) ||
      JSON.stringify(assigned) !== JSON.stringify(initial.runtimeIds));
  useModelDraft(
    !!manual?.trim() ||
      value.name !== initial.name ||
      value.baseUrl !== initial.baseUrl ||
      value.protocol !== initial.protocol ||
      value.noAuth !== initial.noAuth ||
      value.authKind !== initial.authKind ||
      !!value.apiKey ||
      value.models.length > 0 ||
      JSON.stringify(value.runtimeIds) !== JSON.stringify(initial.runtimeIds),
  );
  const canReuseKey =
    provider &&
    provider.credential.kind !== "none" &&
    value.baseUrl.trim().replace(/\/+$/, "") === provider.baseUrl &&
    value.protocol === provider.protocol &&
    value.authKind === provider.authKind;
  const missingAgent = !provider && !value.runtimeIds?.length;
  const keyLabel = value.authKind === "bearer" ? "Bearer Token" : tr("API 密钥");
  const cannotSave = !!working || loading || missingAgent || !!manual?.trim() || conflict;

  function changeConnection(change: Partial<SaveProviderInput>) {
    // 连接变化后丢弃旧接口的结果，手动填写的型号仍然保留。
    sequence.current++;
    setLoading(false);
    setFailure("");
    setCatalog([]);
    setValue({ ...value, ...change, models: value.models.filter((m) => m.source === "manual") });
  }

  async function discover() {
    const request = ++sequence.current;
    setFailure("");
    setFeedback("");
    setLoading(true);
    try {
      const models = await invoke<ModelEntry[]>("preview_provider_models", {
        input: { ...value, models: [], apiKey: value.noAuth ? null : value.apiKey },
        expectedRevision: revision,
      });
      if (sequence.current !== request) return;
      const rejected = new Set(catalog.map((m) => m.id));
      for (const m of value.models) rejected.delete(m.id);
      const ids = new Set(models.map((m) => m.id));
      setCatalog(models);
      setValue((current) => ({
        ...current,
        models: [
          ...current.models.filter((m) => m.source === "manual" && !ids.has(m.id)),
          ...models.filter((m) => !rejected.has(m.id)),
        ],
      }));
    } catch (cause) {
      if (sequence.current === request) setFailure(errorMessage(cause));
    } finally {
      if (sequence.current === request) setLoading(false);
    }
  }
  return (
    <form
      className="provider-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (cannotSave) return;
        const input = value.noAuth ? { ...value, apiKey: null } : value;
        void write("save_provider", { input }).then((result) => {
          if (result) {
            setValue((old) => ({ ...old, apiKey: "" }));
            onDone(value.id);
          }
        });
      }}
    >
      <h3>{provider ? tr("编辑模型服务") : tr("添加模型服务")}</h3>
      {conflict && (
        <p className="provider-error" role="alert">
          {tr("此服务已被其他入口更新。请先保留需要的输入，取消后重新打开服务。")}
        </p>
      )}
      <fieldset className="provider-connection" aria-label={tr("连接信息")} disabled={!!working}>
        <label>
          {tr("服务名称")}
          <input
            required
            maxLength={80}
            placeholder={tr("例如 DeepSeek")}
            value={value.name}
            onChange={(e) => setValue({ ...value, name: e.target.value })}
          />
        </label>
        <label>
          {tr("接口协议")}
          <select
            value={value.protocol}
            onChange={(e) => {
              const protocol = e.target.value as ApiProtocol;
              changeConnection({ protocol, authKind: "apiKey" });
            }}
          >
            {Object.entries(protocolNames).map(([id, name]) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
          </select>
        </label>
        <label>
          {tr("请求地址")}
          <input
            required
            type="url"
            autoComplete="off"
            spellCheck={false}
            placeholder="https://api.example.com/v1"
            value={value.baseUrl}
            onChange={(e) => changeConnection({ baseUrl: e.target.value })}
          />
        </label>
        <div className="provider-auth">
          <select
            aria-label={tr("认证方式")}
            value={value.noAuth ? "none" : value.authKind}
            onChange={(e) =>
              changeConnection({
                apiKey: "",
                noAuth: e.target.value === "none",
                authKind: e.target.value === "bearer" ? "bearer" : "apiKey",
              })
            }
          >
            <option value="apiKey">{tr("API 密钥")}</option>
            {value.protocol === "anthropic" && <option value="bearer">Bearer Token</option>}
            <option value="none">{tr("无需密钥")}</option>
          </select>
          {value.noAuth ? (
            <span>{tr("适用于免密的本地或私有服务")}</span>
          ) : (
            <input
              type="password"
              aria-label={keyLabel}
              autoComplete="new-password"
              required={!canReuseKey}
              placeholder={
                canReuseKey
                  ? tr("留空保留现有密钥")
                  : provider && provider.credential.kind !== "none"
                    ? tr("连接已更改，请重新填写密钥")
                    : __MACOS__
                      ? tr("仅保存在本机 macOS 钥匙串")
                      : tr("仅保存在本机 Windows 凭据管理器")
              }
              value={value.apiKey ?? ""}
              onChange={(e) => changeConnection({ apiKey: e.target.value })}
            />
          )}
        </div>
      </fieldset>
      <ProviderModels
        existing={provider?.models ?? []}
        catalog={catalog}
        selected={value.models}
        onChange={(models) => setValue({ ...value, models })}
        discover={discover}
        ready={!!value.baseUrl.trim() && !!(value.noAuth || value.apiKey?.trim() || canReuseKey)}
        disabled={!!working || conflict}
        loading={loading}
        failure={failure}
        manual={manual}
        setManual={setManual}
      />
      <AgentAssignments
        draft
        value={value.runtimeIds ?? []}
        disabled={!!working}
        required={!provider}
        onChange={(runtimeIds) => setValue({ ...value, runtimeIds })}
      />
      <footer className="modal-actions">
        <button type="button" className="secondary" disabled={!!working} onClick={() => onDone()}>
          {tr("取消")}
        </button>
        <button type="submit" className="primary" disabled={cannotSave}>
          {working ? tr("正在保存…") : provider ? tr("保存更改") : tr("添加并分配")}
        </button>
      </footer>
    </form>
  );
}
