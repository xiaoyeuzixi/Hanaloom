import { useId } from "react";
import { CompactSelect } from "../../components/CompactSelect";
import type { ReasoningEffort } from "../../generated/contracts";

export const reasoningLabels: Record<ReasoningEffort, string> = {
  officialDefault: "默认",
  toolDefault: "默认（旧工具设置）",
  none: "不使用推理 · none",
  minimal: "极少 · minimal",
  low: "低",
  medium: "中 · medium",
  high: "高",
  xhigh: "极高",
  max: "极高",
  ultra: "极高",
  enabled: "开启思考",
  disabled: "关闭思考",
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
  const extreme = efforts.find((effort) => reasoningLabels[effort] === "极高") ?? "xhigh";
  const options = ["officialDefault", "low", "high", extreme] as const;
  const select = (
    <CompactSelect
      label={`${reasoningLabels[value]}${invalid ? " · 重新选择" : ""}`}
      id={id}
      aria-label="思考强度"
      title="思考强度：默认使用模型默认设置"
      value={value}
      disabled={disabled}
      onValueChange={(value) => onChange(value as ReasoningEffort)}
    >
      {options.map((effort) => (
        <option key={effort} value={effort} disabled={!efforts.includes(effort)}>
          {reasoningLabels[effort]}
          {!efforts.includes(effort) && " · 不支持"}
        </option>
      ))}
    </CompactSelect>
  );
  if (compact) return select;
  return (
    <div className="reasoning-field">
      <label htmlFor={id}>
        思考强度
        {select}
      </label>
      {invalid && <p className="field-hint">当前模型不接受原档位，请重新选择。</p>}
    </div>
  );
}
