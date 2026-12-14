import { useState } from "react";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { modelGroups } from "../team/modelChoices";

export function ToolNativeModels({ runtimeId }: { runtimeId: string }) {
  const { inventory, providers } = useIntegrations();
  const [query, setQuery] = useState("");
  const [limit, setLimit] = useState(40);
  const groups = modelGroups(runtimeId, inventory.profiles, providers, []);
  const count = groups.reduce((n, group) => n + group.models.length, 0);
  if (!groups.length) return null;
  const matches = groups.map((group) => ({
    ...group,
    models: group.models.filter((m) =>
      `${group.name} ${m.name} ${m.id}`.toLowerCase().includes(query.trim().toLowerCase()),
    ),
  }));
  return (
    <details>
      <summary>
        {tr("工具已有模型 ·")} {count}
      </summary>
      <p className="field-hint">
        {tr("沿用这个工具的配置，仅供它自己使用。连接变更请在原工具中完成。")}
      </p>
      <input
        aria-label={tr("搜索工具已有模型")}
        placeholder={tr("搜索模型")}
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          setLimit(40);
        }}
      />
      <div className="tool-native-models">
        {matches
          .filter((group) => group.models.length > 0)
          .map((group) => (
            <section key={group.id}>
              <h4>{group.name}</h4>
              <ul>
                {group.models.slice(0, limit).map((model) => (
                  <li key={model.id}>
                    {model.name}
                    {model.name !== model.id ? ` (${model.id})` : ""}
                  </li>
                ))}
              </ul>
              {group.models.length > limit && (
                <button className="text-button" type="button" onClick={() => setLimit(limit + 40)}>
                  {tr("显示更多")}
                </button>
              )}
            </section>
          ))}
      </div>
      {!matches.some((g) => g.models.length) && (
        <p className="field-hint">{tr("没有匹配的型号；会话仍可使用工具当前模型。")}</p>
      )}
    </details>
  );
}
