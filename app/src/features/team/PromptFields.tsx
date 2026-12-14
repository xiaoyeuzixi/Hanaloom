import { invoke } from "@tauri-apps/api/core";
import { ChevronRight, Eye } from "lucide-react";
import { useState } from "react";
import { CompactSelect } from "../../components/CompactSelect";
import type {
  Member,
  PromptLayer,
  PromptMode,
  SessionPrompts,
  TeamPrompt,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { errorMessage } from "../../state/useApplication";

export const noPreset: TeamPrompt = { shared: "", modes: {} };
export const noLayer: PromptLayer = { mode: "append", text: "" };
export const noPrompts: SessionPrompts = { shared: noLayer, members: {} };

export function PromptField({
  label,
  layer,
  change,
  shared = false,
  personal = false,
}: {
  label: string;
  layer: PromptLayer;
  change: (next: PromptLayer) => void;
  shared?: boolean;
  personal?: boolean;
}) {
  const { teams } = useIntegrations();
  const [show, toggle] = useState(false);
  const choices: Record<PromptMode, string> = personal
    ? { inherit: tr("沿用团队"), append: tr("追加个人提示词"), replace: tr("只用个人提示词") }
    : { inherit: tr("沿用预设"), append: tr("追加"), replace: tr("替换") };
  const templates = show
    ? teams.flatMap((team) =>
        [
          { id: team.id, label: tr("{0} · 全员", team.name), text: team.preset.shared },
          ...team.members.map((m) => ({
            id: `${team.id}/${m.id}`,
            label: `${team.name} · ${m.name}`,
            text: m.prompt,
          })),
        ].filter((item) => item.text.trim()),
      )
    : [];
  return (
    <div className="prompt-entry">
      <div className="prompt-heading">
        <span>{label}</span>
        {!shared && (
          <CompactSelect
            aria-label={tr("{0}应用方式", label)}
            value={layer.mode}
            label={choices[layer.mode]}
            onValueChange={(mode) => change({ ...layer, mode: mode as PromptMode })}
          >
            {Object.entries(choices).map(([id, name]) => (
              <option value={id} key={id}>
                {name}
              </option>
            ))}
          </CompactSelect>
        )}
        {teams.length > 0 && (
          <button
            type="button"
            className="text-button"
            aria-expanded={show}
            onClick={() => toggle(!show)}
          >
            {tr("选用模板")}
          </button>
        )}
      </div>
      {show && (
        <div className="prompt-templates">
          {!templates.length && <small>{tr("保存带提示词的团队后即可复用。")}</small>}
          {templates.map((item) => (
            <button
              type="button"
              key={item.id}
              onClick={() => {
                change({ mode: layer.mode === "inherit" ? "append" : layer.mode, text: item.text });
                toggle(false);
              }}
            >
              <strong>{item.label}</strong>
              <small>{item.text.slice(0, 100)}</small>
            </button>
          ))}
        </div>
      )}
      {(shared || layer.mode !== "inherit") && (
        <textarea
          rows={2}
          aria-label={label}
          maxLength={12000}
          placeholder={
            layer.mode === "replace"
              ? tr("替换已有提示词，留空则清除")
              : tr("可选，写下希望 Agent 遵守的要求")
          }
          value={layer.text}
          onChange={(e) => change({ ...layer, text: e.target.value })}
        />
      )}
    </div>
  );
}

export function PromptPanel({
  preset,
  prompts,
  updatePreset,
  updatePrompts,
  single,
}: {
  preset: TeamPrompt;
  prompts?: SessionPrompts;
  updatePreset: (value: TeamPrompt) => void;
  updatePrompts: (value: SessionPrompts) => void;
  single: boolean;
}) {
  return (
    <details className="member-section prompt-panel">
      <summary>
        <ChevronRight size={14} />
        {tr("提示词")}
        <small>
          {[
            preset.shared && tr("团队预设"),
            prompts && (prompts.shared.text || prompts.shared.mode === "replace") && tr("本次会话"),
          ]
            .filter(Boolean)
            .join(" · ") || tr("可选")}
        </small>
      </summary>
      {(!single || preset.shared) && (
        <PromptField
          shared
          label={tr("团队提示词")}
          layer={{ mode: "append", text: preset.shared }}
          change={({ text }) => updatePreset({ ...preset, shared: text })}
        />
      )}
      {prompts && (
        <PromptField
          label={single ? tr("本次会话") : tr("本次会话 · 全员")}
          layer={prompts.shared}
          change={(shared) => updatePrompts({ ...prompts, shared })}
        />
      )}
      <p className="field-hint">{tr("点成员姓名可单独设置并预览。会话提示词只在本次生效。")}</p>
    </details>
  );
}

export function PromptPreview({
  member,
  preset,
  prompts,
}: {
  member: Member;
  preset: TeamPrompt;
  prompts: SessionPrompts;
}) {
  const [result, setResult] = useState<{ key: string; text?: string; error?: string }>();
  const selectedPreset = {
    shared: preset.shared,
    modes: { [member.id]: preset.modes[member.id] ?? "append" },
  };
  const selectedPrompts = {
    shared: prompts.shared,
    members: { [member.id]: prompts.members[member.id] ?? noLayer },
  };
  const key = JSON.stringify([member.id, member.prompt, selectedPreset, selectedPrompts]);
  const showing = result?.key === key;
  return (
    <div className="prompt-preview">
      <button
        type="button"
        className="text-button"
        aria-expanded={showing}
        onClick={async () => {
          if (showing) return setResult(undefined);
          try {
            const text = await invoke<string>("preview_prompt", {
              member,
              preset: selectedPreset,
              prompts: selectedPrompts,
            });
            setResult({ key, text });
          } catch (e) {
            setResult({ key, error: errorMessage(e) });
          }
        }}
      >
        <Eye size={14} />
        {showing ? tr("收起预览") : tr("预览实际提示词")}
      </button>
      {showing &&
        (result.error ? (
          <p role="alert">{result.error}</p>
        ) : (
          <pre>{result.text || tr("未附加提示词")}</pre>
        ))}
    </div>
  );
}
