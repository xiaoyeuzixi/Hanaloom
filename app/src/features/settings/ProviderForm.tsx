import { useState } from "react";
import type { ApiProtocol, Provider, SaveProviderInput } from "../../generated/contracts";
import { useIntegrations } from "../../state/integrations";
import { AgentAssignments } from "./AgentAssignments";

export const protocolNames: Record<ApiProtocol, string> = {
  openAiChat: "OpenAI 兼容 · Chat Completions",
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
  const { write, working, providers, toolModels, setFeedback } = useIntegrations();
  const assigned = toolModels
    .filter((b) => provider && b.providerIds.includes(provider.id))
    .map((b) => b.runtimeId)
    .sort();
  const [initialAssignments] = useState(() => JSON.stringify(assigned));
  const [value, setValue] = useState<SaveProviderInput>(() => ({
    id: provider?.id ?? crypto.randomUUID(),
    name: provider?.name ?? "",
    baseUrl: provider?.baseUrl ?? "",
    protocol: provider?.protocol ?? "openAiChat",
    apiKey: "",
    noAuth: provider?.credential.kind === "none",
    authKind: provider?.authKind ?? "apiKey",
    runtimeIds: assigned,
  }));
  const canReuseKey =
    provider &&
    provider.credential.kind !== "none" &&
    value.baseUrl.trim().replace(/\/+$/, "") === provider.baseUrl &&
    value.protocol === provider.protocol &&
    value.authKind === provider.authKind;
  const missingAgent = !provider && !value.runtimeIds?.length;
  const keyLabel = value.authKind === "bearer" ? "Bearer Token" : "API 密钥";
  return (
    <form
      className="provider-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (working || missingAgent) return;
        if (
          provider &&
          (JSON.stringify(providers.find((p) => p.id === provider.id)) !==
            JSON.stringify(provider) ||
            JSON.stringify(assigned) !== initialAssignments)
        ) {
          setFeedback("此服务已被其他入口更新。输入已保留，请重新核对连接后保存。");
          return;
        }
        const input = value.noAuth ? { ...value, apiKey: null } : value;
        void write("save_provider", { input }).then((result) => {
          if (result) {
            setValue((old) => ({ ...old, apiKey: "" }));
            onDone(value.id);
          }
        });
      }}
    >
      <h3>{provider ? "编辑连接" : "添加模型服务"}</h3>
      <fieldset className="provider-connection" aria-label="连接信息" disabled={!!working}>
        <label>
          服务名称
          <input
            required
            maxLength={80}
            placeholder="例如 DeepSeek"
            value={value.name}
            onChange={(e) => setValue({ ...value, name: e.target.value })}
          />
        </label>
        <label>
          接口协议
          <select
            value={value.protocol}
            onChange={(e) => {
              const protocol = e.target.value as ApiProtocol;
              setValue({ ...value, protocol, authKind: "apiKey" });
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
          请求地址
          <input
            required
            type="url"
            autoComplete="off"
            spellCheck={false}
            placeholder="https://api.example.com/v1"
            value={value.baseUrl}
            onChange={(e) => setValue({ ...value, baseUrl: e.target.value })}
          />
        </label>
        <div className="provider-auth">
          <select
            aria-label="认证方式"
            value={value.noAuth ? "none" : value.authKind}
            onChange={(e) =>
              setValue({
                ...value,
                noAuth: e.target.value === "none",
                authKind: e.target.value === "bearer" ? "bearer" : "apiKey",
              })
            }
          >
            <option value="apiKey">API 密钥</option>
            {value.protocol === "anthropic" && <option value="bearer">Bearer Token</option>}
            <option value="none">无需密钥</option>
          </select>
          {value.noAuth ? (
            <span>适用于免密的本地或私有服务</span>
          ) : (
            <input
              type="password"
              aria-label={keyLabel}
              autoComplete="new-password"
              required={!canReuseKey}
              placeholder={
                canReuseKey
                  ? "留空保留现有密钥"
                  : provider && provider.credential.kind !== "none"
                    ? "连接已更改，请重新填写密钥"
                    : "仅保存在本机 Windows 凭据管理器"
              }
              value={value.apiKey ?? ""}
              onChange={(e) => setValue({ ...value, apiKey: e.target.value })}
            />
          )}
        </div>
      </fieldset>
      <AgentAssignments
        draft
        value={value.runtimeIds ?? []}
        disabled={!!working}
        required={!provider}
        onChange={(runtimeIds) => setValue({ ...value, runtimeIds })}
      />
      <footer className="modal-actions">
        <button type="button" className="secondary" disabled={!!working} onClick={() => onDone()}>
          取消
        </button>
        <button type="submit" className="primary" disabled={!!working || missingAgent}>
          {working ? "正在保存…" : provider ? "保存更改" : "添加并分配"}
        </button>
      </footer>
    </form>
  );
}
