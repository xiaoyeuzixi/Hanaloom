import { Check } from "lucide-react";
import type { ExtensionEntry, Member } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { skillVersionLabel } from "../../state/skillVersions";
import { MemberSection } from "./MemberSection";

export function MemberBindings({
  member,
  onChange,
}: {
  member: Member;
  onChange: (m: Member) => void;
}) {
  const { extensions, hanaloomTools } = useIntegrations();
  const services = extensions.filter((e) => e.kind === "mcp" && e.enabled);
  const enabled = services.filter((e) => !member.mcpIds || member.mcpIds.includes(e.id));
  const selected = (member.bindings ?? []).filter((b) => b.kind === "skill");
  const installed = extensions.filter((e) => e.kind === "skill");
  const skills = installed.filter((e) => e.enabled || selected.some((b) => b.id === e.id));
  function choose(id: string, checked: boolean, skill?: ExtensionEntry) {
    const sameName = checked && skill && `skill:${skill.name}:`;
    const next: Member["bindings"] = [];
    let replaced = false;
    for (const binding of member.bindings ?? []) {
      // 内容标识中的名称也能识别已经移除的旧版本。
      if (
        binding.kind === "skill" &&
        (binding.id === id || (sameName && binding.id.startsWith(sameName)))
      ) {
        if (checked && !replaced) next.push({ kind: "skill", id });
        replaced = true;
      } else {
        next.push(binding);
      }
    }
    if (checked && !replaced) next.push({ kind: "skill", id });
    onChange({ ...member, bindings: next });
  }
  return (
    <>
      {!hanaloomTools && (
        <p className="field-hint">
          {tr("Hanaloom 扩展工具已关闭。下方选择会保留，新运行只使用原生工具。")}
        </p>
      )}
      <MemberSection label={tr("MCP 服务")} count={enabled.length}>
        {services.length === 0 && (
          <p className="field-hint">{tr("可在设置中安装并启用 MCP 服务。")}</p>
        )}
        {services.length > 0 && (
          <>
            <div className="member-skill-list">
              {services.map((service) => {
                const checked = enabled.includes(service);
                return (
                  <label className="member-skill-row" key={service.id}>
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={(e) => {
                        const ids = enabled.map((item) => item.id);
                        onChange({
                          ...member,
                          mcpIds: e.target.checked
                            ? [...ids, service.id]
                            : ids.filter((id) => id !== service.id),
                        });
                      }}
                    />
                    <span className="skill-checkbox" aria-hidden="true">
                      {checked && <Check size={12} />}
                    </span>
                    <span className="skill-name">{service.name}</span>
                    <small>
                      {service.tools.length} {tr("个工具")}
                    </small>
                  </label>
                );
              })}
            </div>
            <div className="mcp-select-actions">
              <button
                className="text-button"
                type="button"
                disabled={!member.mcpIds}
                onClick={() => {
                  const next = { ...member };
                  delete next.mcpIds;
                  onChange(next);
                }}
              >
                {tr("跟随全局")}
              </button>
              <button
                className="text-button"
                type="button"
                onClick={() => onChange({ ...member, mcpIds: [] })}
              >
                {tr("全部关闭")}
              </button>
            </div>
          </>
        )}
      </MemberSection>
      <MemberSection label={tr("技能")} count={selected.length}>
        {skills.length === 0 && (
          <p className="field-hint">{tr("可在「设置 → 技能」中添加技能。")}</p>
        )}
        {skills.length > 0 && (
          <div className="member-skill-list">
            {skills.map((skill) => {
              const checked = selected.some((b) => b.id === skill.id);
              const multipleVersions = installed.some(
                (other) => other.id !== skill.id && other.name === skill.name,
              );
              const version =
                multipleVersions || !/^[0-9a-f]{10}$/.test(skill.version)
                  ? skillVersionLabel(skill, installed)
                  : "";
              const details = [
                version,
                skill.fileCount && tr("{0} 个配套文件", skill.fileCount),
                !skill.enabled && tr("已停用"),
              ]
                .filter(Boolean)
                .join(" · ");
              return (
                <label className="member-skill-row" key={skill.id}>
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={!checked && !skill.enabled}
                    onChange={(e) => choose(skill.id, e.target.checked, skill)}
                  />
                  <span className="skill-checkbox" aria-hidden="true">
                    {checked && <Check size={12} strokeWidth={2.6} />}
                  </span>
                  <span className="skill-name">{skill.name}</span>
                  {details && <small>{details}</small>}
                </label>
              );
            })}
          </div>
        )}
        {selected
          .filter((b) => !skills.some((e) => e.id === b.id))
          .map((b) => (
            <button
              type="button"
              className="text-button"
              key={b.id}
              onClick={() => choose(b.id, false)}
            >
              {tr("移除已失效的技能选择")}
            </button>
          ))}
      </MemberSection>
    </>
  );
}
