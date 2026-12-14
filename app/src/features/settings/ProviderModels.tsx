import { Check, Download, LoaderCircle } from "lucide-react";
import { useState } from "react";
import type { ModelEntry } from "../../generated/contracts";
import { tr } from "../../i18n.ts";

export function ProviderModels({
  existing,
  catalog,
  selected,
  onChange,
  discover,
  ready,
  disabled,
  loading,
  failure,
  manual,
  setManual,
}: {
  existing: ModelEntry[];
  catalog: ModelEntry[];
  selected: ModelEntry[];
  onChange: (models: ModelEntry[]) => void;
  discover: () => Promise<void>;
  ready: boolean;
  disabled: boolean;
  loading: boolean;
  failure: string;
  manual: string | null;
  setManual: (value: string | null) => void;
}) {
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(30);
  const saved = new Set(existing.map((m) => m.id));
  const chosen = new Map(selected.map((m) => [m.id, m]));
  const options = new Map(
    [...selected.filter((m) => m.source === "manual"), ...catalog].map((m) => [m.id, m]),
  );
  const additions = [...options.values()].filter((m) => !saved.has(m.id));
  const search = query.trim().toLowerCase();
  const shown = search
    ? additions.filter((m) => `${m.name} ${m.id}`.toLowerCase().includes(search))
    : additions;
  const all = shown.every((m) => chosen.has(m.id));
  const count = additions.filter((m) => chosen.has(m.id)).length;
  const id = manual?.trim() ?? "";
  const duplicate = saved.has(id) || chosen.has(id);

  function add() {
    if (!id || duplicate) return;
    const entry = options.get(id) ?? {
      id,
      name: id,
      source: "manual",
      capabilities: {
        contextWindow: null,
        maxOutputTokens: null,
        imageInput: null,
        reasoningEfforts: [],
      },
    };
    onChange([...selected, entry]);
    setManual(null);
    setQuery("");
  }

  return (
    <fieldset
      className="provider-models"
      aria-label={tr("选择模型")}
      disabled={disabled || loading}
    >
      <div className="assignment-heading">
        <strong>{tr("模型")}</strong>
        <span role="status">
          {saved.size > 0 && tr("已有 {0} 个", saved.size)}
          {saved.size > 0 && additions.length > 0 && " · "}
          {additions.length > 0
            ? tr("已选 {0} / {1}", count, additions.length)
            : catalog.length > 0 && tr(" · 无新增")}
        </span>
        <button
          className="text-button"
          type="button"
          onClick={() => setManual(manual === null ? "" : null)}
        >
          {manual === null ? tr("手动添加") : tr("收起")}
        </button>
        <button
          type="button"
          className="secondary"
          disabled={!ready}
          onClick={() => {
            setQuery("");
            setLimit(30);
            void discover();
          }}
        >
          {loading ? (
            <LoaderCircle size={14} aria-hidden="true" />
          ) : (
            <Download size={14} aria-hidden="true" />
          )}
          {loading ? tr("正在获取…") : tr("获取模型")}
        </button>
      </div>
      {failure && (
        <p role="alert" className="provider-error">
          {failure}
        </p>
      )}
      {manual !== null && (
        <div className="inline-form">
          <input
            aria-label={tr("模型 ID")}
            placeholder={tr("填写服务支持的完整模型 ID")}
            spellCheck={false}
            maxLength={512}
            value={manual}
            onChange={(e) => setManual(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                e.preventDefault();
                add();
              }
            }}
          />
          <button type="button" className="secondary" disabled={!id || duplicate} onClick={add}>
            {duplicate ? tr("已添加") : tr("添加")}
          </button>
        </div>
      )}
      {additions.length > 0 && (
        <div className="provider-picker">
          <div className="provider-filter">
            <input
              type="search"
              aria-label={tr("筛选可添加的模型")}
              placeholder={tr("搜索模型名称或 ID")}
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setLimit(30);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.nativeEvent.isComposing) e.preventDefault();
              }}
            />
            <button
              type="button"
              className="text-button"
              disabled={!shown.length}
              onClick={() => {
                for (const m of shown) {
                  if (all) chosen.delete(m.id);
                  else chosen.set(m.id, m);
                }
                onChange([...chosen.values()]);
              }}
            >
              {all && shown.length ? tr("取消全选") : tr("全选")}
              {search && tr("匹配项")}
            </button>
          </div>
          <div className="provider-options">
            {shown.slice(0, limit).map((model) => (
              <label className="provider-option" key={model.id} title={model.id}>
                <span className="agent-check">
                  <input
                    type="checkbox"
                    checked={chosen.has(model.id)}
                    onChange={(e) => {
                      if (e.target.checked) chosen.set(model.id, model);
                      else chosen.delete(model.id);
                      onChange([...chosen.values()]);
                    }}
                  />
                  <Check size={11} strokeWidth={3} aria-hidden="true" />
                </span>
                <span>{model.name || model.id}</span>
                {model.name && model.name !== model.id && <small>{model.id}</small>}
              </label>
            ))}
            {!shown.length && <p className="field-hint">{tr("没有匹配的模型。")}</p>}
            {shown.length > limit && (
              <button type="button" className="text-button" onClick={() => setLimit(limit + 30)}>
                {tr("显示更多")}
              </button>
            )}
          </div>
        </div>
      )}
    </fieldset>
  );
}
