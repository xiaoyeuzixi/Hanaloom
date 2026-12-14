import { useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import { CompactSelect } from "../../components/CompactSelect";
import { Modal } from "../../components/Modal";
import type {
  Member,
  PermissionMode,
  PromptLayer,
  PromptMode,
  SessionPrompts,
  TeamPrompt,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { memberModel, selectableEfforts } from "../../state/modelPresets";
import { MemberBindings } from "./MemberBindings";
import { ModelPicker } from "./ModelPicker";
import { selectRuntime } from "./modelChoices";
import { noLayer, noPreset, noPrompts, PromptField, PromptPreview } from "./PromptFields";
import { permissionLabels, permissionModes } from "./permissions";
import { ReasoningField } from "./ReasoningField";
import "./member-editor.css";

export function createMember(name = "Agent", prompt = ""): Member {
  return {
    bindings: [],
    id: crypto.randomUUID(),
    name,
    runtime: "",
    prompt,
    reasoning: "officialDefault",
    permission: "workspace",
    model: null,
    nativeModel: null,
  };
}

export function MemberEditor({
  title = tr("Agent 设置"),
  member,
  permissionCeiling,
  preset,
  prompts,
  lockedLayers = false,
  busy = false,
  error = "",
  onSave,
  onClose,
}: {
  title?: string;
  member: Member;
  permissionCeiling?: PermissionMode;
  preset?: TeamPrompt;
  prompts?: SessionPrompts;
  lockedLayers?: boolean;
  busy?: boolean;
  error?: string;
  onSave: (member: Member, mode: PromptMode, layer: PromptLayer) => void;
  onClose: () => void;
}) {
  const [value, setValue] = useState(member);
  const [mode, setMode] = useState<PromptMode>(preset?.modes[member.id] ?? "append");
  const [layer, setLayer] = useState(prompts?.members[member.id] ?? noLayer);
  const [notice, setNotice] = useState("");
  const {
    selectableRuntimes: runtimes,
    disabledRuntimes,
    runtimeName,
    providers,
    toolModels,
    presetMatches,
    catalogEntries,
    inventory,
  } = useIntegrations();
  const runtimeEntry = runtimes.find((r) => r.id === value.runtime);
  const toolDisabled = disabledRuntimes.includes(value.runtime);
  const {
    modelId,
    profile,
    provider,
    entry,
    preset: modelPreset,
  } = memberModel(value, providers, inventory.profiles, presetMatches, catalogEntries);
  const missingService = !!value.model && !provider;
  const efforts = selectableEfforts(
    runtimeEntry?.reasoningEfforts ?? [],
    entry?.capabilities.reasoningEfforts,
    modelPreset?.efforts,
  );
  const invalidReasoning = !efforts.includes(value.reasoning);
  return (
    <Modal title={title} onClose={onClose} className="member-editor-dialog">
      <form
        className="member-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (busy || invalidReasoning || toolDisabled) return;
          onSave(value, mode, layer);
        }}
      >
        <div className="member-editor-fields">
          <label>
            {tr("显示名称")}
            <input
              required
              maxLength={40}
              value={value.name}
              onChange={(e) => setValue({ ...value, name: e.target.value })}
            />
          </label>
          <div className="model-field">
            <span>{tr("Agent 工具")}</span>
            <CompactSelect
              aria-label={tr("Agent 工具")}
              className="member-agent-picker"
              label={runtimeName(value.runtime)}
              optionIcon={(id) => <AgentIcon runtime={id} />}
              value={value.runtime}
              onValueChange={(runtime) => {
                const choice = selectRuntime(runtime, providers, toolModels, value);
                setNotice(choice.model || choice.nativeModel ? "" : tr("请为新工具选择模型。"));
                setValue({
                  ...value,
                  ...choice,
                  reasoning: "officialDefault",
                });
              }}
            >
              {!runtimes.some((r) => r.id === value.runtime) && (
                <option value={value.runtime} disabled>
                  {runtimeName(value.runtime)} {tr("· 已停用")}
                </option>
              )}
              {runtimes.map((runtime) => (
                <option key={runtime.id} value={runtime.id}>
                  {runtimeName(runtime.id)}
                  {runtime.runnable
                    ? tr(" · 可用")
                    : runtime.installed
                      ? tr(" · 待确认兼容性")
                      : ""}
                </option>
              ))}
            </CompactSelect>
          </div>
          <div className="field-pair">
            <div className="model-field">
              <span>{tr("模型")}</span>
              <ModelPicker
                key={value.runtime}
                member={value}
                label={missingService ? tr("重新选择模型") : modelId || tr("选择模型")}
                onSelect={(choice) => {
                  setValue({ ...value, ...choice });
                  setNotice("");
                }}
              />
              <p className="field-hint">
                {missingService
                  ? tr("{0} 的服务已移除，请重新选择模型。", modelId)
                  : (provider?.name ?? profile?.name ?? tr("请选择要使用的模型"))}
              </p>
            </div>
            <ReasoningField
              efforts={efforts}
              value={value.reasoning}
              onChange={(reasoning) => setValue({ ...value, reasoning })}
            />
          </div>
          {notice && (
            <p role="status" className="field-hint">
              {notice}
            </p>
          )}
          {permissionCeiling && (
            <div className="model-field">
              <span>{tr("文件权限")}</span>
              <CompactSelect
                aria-label={tr("成员文件权限")}
                value={value.permission}
                label={permissionLabels[value.permission]}
                onValueChange={(next) => {
                  const permission = permissionModes.find((p) => p === next);
                  if (permission) setValue({ ...value, permission });
                }}
              >
                {permissionModes
                  .slice(0, permissionModes.indexOf(permissionCeiling) + 1)
                  .map((p) => (
                    <option key={p} value={p}>
                      {permissionLabels[p]}
                    </option>
                  ))}
              </CompactSelect>
            </div>
          )}
          <PromptField
            label={preset ? tr("成员提示词") : tr("会话提示词")}
            personal={!!preset}
            shared={!preset || lockedLayers}
            layer={{ mode, text: value.prompt }}
            change={(next) => {
              if (!lockedLayers) setMode(next.mode);
              setValue({ ...value, prompt: next.text });
            }}
          />
          {prompts && !lockedLayers && (
            <PromptField label={tr("本次会话 · 仅此成员")} layer={layer} change={setLayer} />
          )}
          {lockedLayers && (
            <p className="field-hint">{tr("已启动任务沿用原有团队和会话预设，可预览最终内容。")}</p>
          )}
          <PromptPreview
            member={value}
            preset={{ ...(preset ?? noPreset), modes: { [member.id]: mode } }}
            prompts={{ ...(prompts ?? noPrompts), members: { [member.id]: layer } }}
          />
          <MemberBindings member={value} onChange={setValue} />
          {error && <p role="alert">{error}</p>}
        </div>
        <footer className="modal-actions">
          <button type="button" className="secondary" onClick={onClose}>
            {tr("取消")}
          </button>
          <button
            className="primary"
            type="submit"
            disabled={busy || invalidReasoning || toolDisabled}
          >
            {tr("应用")}
          </button>
        </footer>
      </form>
    </Modal>
  );
}
