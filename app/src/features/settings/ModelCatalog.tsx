import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import type { ModelSettings, ModelTestResult, Provider } from "../../generated/contracts";
import { useIntegrations } from "../../state/integrations";

function ModelConfiguration({
  providerId,
  modelId,
  onClose,
}: {
  providerId: string;
  modelId: string;
  onClose: () => void;
}) {
  const { providers, modelSettings, configure, working, presetMatches, catalogEntries } =
    useIntegrations();
  const provider = providers.find((p) => p.id === providerId);
  const defaults = provider?.models.find((m) => m.id === modelId)?.capabilities;
  const match = presetMatches[providerId]?.[modelId];
  const automatic = match?.automatic ?? match?.current;
  const saved: ModelSettings = modelSettings.find(
    (s) => s.providerId === providerId && s.modelId === modelId,
  ) ?? { providerId, modelId, contextWindow: null, imageInput: null };
  const savedKey = JSON.stringify(saved);
  const [draft, setDraft] = useState<{ base: string; settings: ModelSettings }>();
  const [presetQuery, setPresetQuery] = useState("");
  const value = draft?.settings ?? saved;
  const conflict = !!draft && draft.base !== savedKey;
  function setValue(settings: ModelSettings) {
    setDraft({ base: draft?.base ?? savedKey, settings });
  }
  const alternatives = automatic?.candidates ?? [];
  const eligible = catalogEntries.filter(
    (p) => provider && p.protocols.includes(provider.protocol),
  );
  const preset = value.presetId
    ? eligible.find((p) => p.id === value.presetId)
    : catalogEntries.find((p) => p.id === automatic?.presetId);
  const contextOnly = !value.presetId && automatic?.origin === "contextOnly";
  const protocolPreset = contextOnly ? undefined : preset;
  const search = presetQuery.trim().toLowerCase();
  const presetOptions = eligible.filter(
    (p) =>
      p.id === value.presetId ||
      p.id === automatic?.presetId ||
      alternatives.includes(p.id) ||
      (search ? p.id.toLowerCase().includes(search) : p.efforts.length > 0),
  );
  const reference = preset?.contextWindow;
  const declared = defaults?.contextWindow;
  const useService =
    declared != null && (!!preset?.contextCatalogUrl || reference == null || declared < reference);
  const context = useService ? declared : reference;
  const images = defaults?.imageInput ?? protocolPreset?.imageInput;
  return (
    <form
      className="model-configuration"
      onSubmit={(e) => {
        e.preventDefault();
        if (conflict) return;
        void configure({ type: "configureModel", settings: value }).then((next) => {
          if (next) onClose();
        });
      }}
    >
      <strong>{modelId}</strong>
      <label>
        模型预设
        <select
          value={value.presetId ?? ""}
          onChange={(e) =>
            setValue({
              ...value,
              presetId: e.target.value || undefined,
              matchPrefixAliases: e.target.value ? value.matchPrefixAliases : undefined,
            })
          }
        >
          <option value="">自动识别{automatic?.presetId ? ` · ${automatic.presetId}` : ""}</option>
          {value.presetId && !eligible.some((p) => p.id === value.presetId) && (
            <option value={value.presetId} disabled>
              {value.presetId} · 已不可用
            </option>
          )}
          {presetOptions.map((p) => (
            <option value={p.id} key={p.id}>
              {p.id}
              {alternatives.includes(p.id) ? " · 候选" : ""}
            </option>
          ))}
        </select>
      </label>
      <details className="preset-search">
        <summary>查找其他预设</summary>
        <input
          aria-label="搜索预设"
          placeholder="搜索型号，结果显示在上方"
          type="search"
          value={presetQuery}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) e.preventDefault();
          }}
          onChange={(e) => setPresetQuery(e.target.value)}
        />
      </details>
      {value.presetId && (
        <label className="preset-prefix">
          <input
            type="checkbox"
            checked={!!value.matchPrefixAliases}
            onChange={(e) =>
              setValue({ ...value, matchPrefixAliases: e.target.checked || undefined })
            }
          />
          同一服务内匹配其他前缀的同名模型
        </label>
      )}
      <label>
        上下文窗口（token）
        <input
          type="number"
          min={1024}
          max={100000000}
          step={1}
          placeholder={context != null ? `默认 · ${context.toLocaleString("zh-CN")} token` : "默认"}
          value={value.contextWindow ?? ""}
          onChange={(e) =>
            setValue({ ...value, contextWindow: e.target.value ? Number(e.target.value) : null })
          }
        />
      </label>
      <label>
        图片输入
        <select
          value={value.imageInput === null ? "default" : String(value.imageInput)}
          onChange={(e) =>
            setValue({
              ...value,
              imageInput: e.target.value === "default" ? null : e.target.value === "true",
            })
          }
        >
          <option value="default">
            {images === true ? "默认 · 支持" : images === false ? "默认 · 不支持" : "默认"}
          </option>
          <option value="true">支持</option>
          <option value="false">不支持</option>
        </select>
      </label>
      {conflict && (
        <p role="status" className="field-hint">
          此型号的设置已有更新。
          <button type="button" className="text-button" onClick={() => setDraft(undefined)}>
            载入最新设置
          </button>
        </p>
      )}
      <div className="inline-form">
        <button
          type="button"
          className="text-button"
          onClick={() => setValue({ providerId, modelId, contextWindow: null, imageInput: null })}
        >
          恢复默认
        </button>
        <button type="button" className="secondary" onClick={onClose}>
          取消
        </button>
        <button type="submit" className="primary" disabled={!!working || conflict}>
          保存
        </button>
      </div>
    </form>
  );
}

export function ModelCatalog({ provider }: { provider: Provider }) {
  const { write, run, working, setFeedback } = useIntegrations();
  const [query, setQuery] = useState("");
  const [modelId, setModelId] = useState("");
  const [page, setPage] = useState(0);
  const [result, setResult] = useState<Record<string, string>>({});
  const [editing, setEditing] = useState<string | null>(null);
  const empty = provider.models.length === 0;
  const filtered = provider.models.filter((m) =>
    `${m.id} ${m.name}`.toLowerCase().includes(query.toLowerCase()),
  );
  if (editing)
    return (
      <div className="model-catalog">
        <button className="text-button service-back" type="button" onClick={() => setEditing(null)}>
          返回模型列表
        </button>
        <ModelConfiguration
          key={editing}
          providerId={provider.id}
          modelId={editing}
          onClose={() => setEditing(null)}
        />
      </div>
    );
  return (
    <div className="model-catalog">
      <div className="section-heading">
        <div>
          <h3>
            模型 <span className="service-count">{provider.models.length}</span>
          </h3>
        </div>
        <button
          className={empty ? "primary" : "secondary"}
          type="button"
          disabled={!!working}
          onClick={() =>
            void write(
              "discover_models",
              { providerId: provider.id },
              "正在获取模型，最多等待 40 秒…",
            )
          }
        >
          获取模型
        </button>
      </div>
      {empty ? (
        <p className="field-hint">从服务获取模型列表，或直接填写模型 ID。</p>
      ) : (
        <>
          <input
            aria-label="搜索模型"
            placeholder="搜索模型名称或 ID"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setPage(0);
            }}
          />
          <p className="field-hint">
            配置可调整模型预设、上下文与图片输入。测试会发送一次简短请求。
          </p>
        </>
      )}
      <div className="model-list">
        {filtered.slice(page * 20, (page + 1) * 20).map((model) => (
          <div className="model-row" key={model.id}>
            <div>
              <strong>{model.name}</strong>
              {model.name !== model.id && <span>{model.id}</span>}
              {result[model.id] && <span role="status">{result[model.id]}</span>}
            </div>
            <button className="text-button" type="button" onClick={() => setEditing(model.id)}>
              配置
            </button>
            <button
              className="text-button"
              type="button"
              disabled={!!working}
              onClick={() =>
                void run("正在测试模型，最多等待 40 秒…", async () => {
                  setResult((old) => ({ ...old, [model.id]: "正在测试…" }));
                  const tested = await invoke<ModelTestResult>("test_model", {
                    providerId: provider.id,
                    modelId: model.id,
                  });
                  setResult((old) => ({
                    ...old,
                    [model.id]: `已收到回复 · ${tested.elapsedMs} ms`,
                  }));
                  setFeedback(tested.message);
                  return tested;
                }).then((tested) => {
                  if (!tested)
                    setResult((old) => ({
                      ...old,
                      [model.id]: "本次测试未通过，请查看上方提示。",
                    }));
                })
              }
            >
              测试
            </button>
          </div>
        ))}
      </div>
      {!empty && !filtered.length && <p className="field-hint">没有匹配的模型。</p>}
      {filtered.length > 20 && (
        <div className="pagination">
          <button type="button" disabled={page === 0} onClick={() => setPage(page - 1)}>
            上一页
          </button>
          <span>
            {page + 1} / {Math.ceil(filtered.length / 20)}
          </span>
          <button
            type="button"
            disabled={(page + 1) * 20 >= filtered.length}
            onClick={() => setPage(page + 1)}
          >
            下一页
          </button>
        </div>
      )}
      <details className="manual-model" open={empty}>
        <summary>添加自定义模型</summary>
        <form
          className="inline-form"
          onSubmit={(e) => {
            e.preventDefault();
            void write("add_model", { providerId: provider.id, modelId }).then((next) => {
              if (next) setModelId("");
            });
          }}
        >
          <input
            required
            maxLength={512}
            aria-label="模型 ID"
            placeholder="填写服务支持的完整模型 ID"
            value={modelId}
            onChange={(e) => setModelId(e.target.value)}
          />
          <button className="secondary" type="submit" disabled={!!working}>
            添加
          </button>
        </form>
      </details>
    </div>
  );
}
