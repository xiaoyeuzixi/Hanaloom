import { useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import { CompactSelect } from "../../components/CompactSelect";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";

export function RuntimeValidation() {
  const { providers, runtimes, validation, runtimeName } = useIntegrations();
  const [providerId, setProviderId] = useState(
    () => localStorage.getItem("validation-provider") ?? "",
  );
  const [model, setModel] = useState(() => localStorage.getItem("validation-model") ?? "");
  const [runtime, setRuntime] = useState("");
  const available = providers.filter(
    (p) => p.source === "manual" && p.credential.kind !== "native",
  );
  const provider = available.find((p) => p.id === providerId);
  return (
    <details className="runtime-details">
      <summary>
        {tr("验证模型调用")}
        {validation.running ? tr(" · 进行中") : ""}
      </summary>
      <p className="field-hint">
        {tr(
          "使用你选择的模型进行两轮真实会话，检查提示词和上下文。缺少工具时自动通过应用安装；验证会话保留在会话列表。",
        )}
      </p>
      <div className="inline-form">
        <select
          aria-label={tr("验证模型服务")}
          value={providerId}
          disabled={validation.running}
          onChange={(e) => {
            setProviderId(e.target.value);
            setModel("");
            localStorage.setItem("validation-provider", e.target.value);
            localStorage.removeItem("validation-model");
          }}
        >
          <option value="">{tr("选择模型服务")}</option>
          {available.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
        <select
          aria-label={tr("验证模型")}
          value={model}
          disabled={validation.running || !provider}
          onChange={(e) => {
            setModel(e.target.value);
            localStorage.setItem("validation-model", e.target.value);
          }}
        >
          <option value="">{tr("选择模型")}</option>
          {provider?.models.map((m) => (
            <option key={m.id} value={m.id}>
              {m.id}
            </option>
          ))}
        </select>
        <CompactSelect
          label={runtime ? runtimeName(runtime) : tr("全部已接入工具")}
          optionIcon={(value) => (value ? <AgentIcon runtime={value} /> : null)}
          aria-label={tr("验证 Agent")}
          value={runtime}
          disabled={validation.running}
          onValueChange={setRuntime}
        >
          <option value="">{tr("全部已接入工具")}</option>
          {runtimes.map((r) => (
            <option key={r.id} value={r.id}>
              {r.name}
            </option>
          ))}
        </CompactSelect>
      </div>
      {validation.running ? (
        <button className="secondary" type="button" onClick={() => void validation.cancel()}>
          {tr("停止验证")}
        </button>
      ) : (
        <button
          className="secondary"
          type="button"
          disabled={!provider || !model}
          onClick={() =>
            void validation.start(
              runtime ? [runtime] : runtimes.map((r) => r.id),
              providerId,
              model,
              new Set(runtimes.filter((r) => r.runnable).map((r) => r.id)),
            )
          }
        >
          {tr("安装并验证")}
        </button>
      )}
      <div aria-live="polite">
        {validation.results.map((r) => (
          <p className="field-hint" key={r.runtime}>
            <AgentIcon runtime={r.runtime} /> {tr("{0}：{1}", runtimeName(r.runtime), r.status)}
          </p>
        ))}
      </div>
    </details>
  );
}
