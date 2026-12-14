import { useId } from "react";
import { CompactSelect } from "../../components/CompactSelect";
import type { ReasoningEffort } from "../../generated/contracts";
import { tr } from "../../i18n.ts";

export const reasoningLabels: Record<ReasoningEffort, string> = {
  get officialDefault() {
    return tr("默认");
  },
  get toolDefault() {
    return tr("默认（旧工具设置）");
  },
  get none() {
    return tr("不使用推理 · none");
  },
  get minimal() {
    return tr("极少 · minimal");
  },
  get low() {
    return tr("低");
  },
  get medium() {
    return tr("中 · medium");
  },
  get high() {
    return tr("高");
  },
  get xhigh() {
    return tr("极高");
  },
  get max() {
    return tr("极高");
  },
  get ultra() {
    return tr("极高");
  },
  get enabled() {
    return tr("开启思考");
  },
  get disabled() {
    return tr("关闭思考");
  },
};

export function ReasoningField({
  value,
  onChange,
  compact = false,
  disabled = false,
  efforts,
}: {
  value: ReasoningEffort;
  onChange: (value: ReasoningEffort) => void;
  compact?: boolean;
  disabled?: boolean;
  efforts: ReasoningEffort[];
}) {
  const id = useId();
  const invalid = !efforts.includes(value);
  const extreme = efforts.find((effort) => ["xhigh", "max", "ultra"].includes(effort)) ?? "xhigh";
  const options = ["officialDefault", "low", "high", extreme] as const;
  const select = (
    <CompactSelect
      label={`${reasoningLabels[value]}${invalid ? tr(" · 重新选择") : ""}`}
      id={id}
      aria-label={tr("思考强度")}
      title={tr("思考强度：默认使用模型默认设置")}
      value={value}
      disabled={disabled}
      onValueChange={(value) => onChange(value as ReasoningEffort)}
    >
      {options.map((effort) => (
        <option key={effort} value={effort} disabled={!efforts.includes(effort)}>
          {reasoningLabels[effort]}
          {!efforts.includes(effort) && tr(" · 不支持")}
        </option>
      ))}
    </CompactSelect>
  );
  if (compact) return select;
  return (
    <div className="reasoning-field">
      <label htmlFor={id}>
        {tr("思考强度")}
        {select}
      </label>
      {invalid && <p className="field-hint">{tr("当前模型不接受原档位，请重新选择。")}</p>}
    </div>
  );
}
