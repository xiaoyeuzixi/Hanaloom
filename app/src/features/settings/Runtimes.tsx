import { useEffect, useState } from "react";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { RuntimeItem } from "./RuntimeItem";
import { RuntimeValidation } from "./RuntimeValidation";
import "./runtimes.css";

export function Runtimes({ active }: { active: boolean }) {
  const {
    runtimes,
    runtimeName,
    disabledRuntimes,
    toolUpdates,
    checkingUpdates,
    checkUpdates,
    operations,
    scan,
    refreshInventory,
    working,
  } = useIntegrations();
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("enabled");
  const installedKey = runtimes
    .filter((r) => r.installed)
    .map((r) => {
      const last = [...operations].reverse().find((o) => o.runtimeId === r.id && o.finished);
      return `${r.id}:${r.installedVersion}:${last?.id ?? ""}`;
    })
    .join("|");
  useEffect(() => {
    if (active) refreshInventory();
  }, [active, refreshInventory]);
  useEffect(() => {
    if (active && installedKey) void checkUpdates();
  }, [active, installedKey, checkUpdates]);
  const inCategory = (id: string, group: string) => {
    const r = runtimes.find((r) => r.id === id);
    const disabled = disabledRuntimes.includes(id);
    if (group === "disabled") return disabled;
    if (group === "updates")
      return (
        !!r?.installed &&
        toolUpdates.some(
          (u) =>
            u.runtimeId === id &&
            u.status === "available" &&
            u.installedVersion === r.installedVersion,
        )
      );
    if (group === "uninstalled") return !r?.installed && !disabled;
    return !!r?.installed && !disabled;
  };
  const categories = [
    ["enabled", tr("已启用")],
    ["disabled", tr("已停用")],
    ["updates", tr("待更新")],
    ["uninstalled", tr("未安装")],
  ] as const;
  const filtered = runtimes.filter(
    (r) =>
      inCategory(r.id, category) &&
      `${runtimeName(r.id)} ${r.id}`.toLowerCase().includes(query.trim().toLowerCase()),
  );
  return (
    <section className="runtimes-page" aria-label={tr("Agent 工具管理")}>
      <div className="section-heading">
        <div>
          <h3>{tr("Agent 工具")}</h3>
          <p>
            {__MACOS__
              ? tr("请先安装 Node.js 24 或更高版本及 npm。")
              : tr("安装时自动检查 Node.js 和 npm，缺少时下载到应用目录。")}
          </p>
        </div>
        <button
          className="secondary"
          type="button"
          disabled={checkingUpdates}
          onClick={() => void checkUpdates(true)}
        >
          {checkingUpdates ? tr("正在检查…") : tr("检查更新")}
        </button>
      </div>
      <RuntimeValidation />
      <nav className="runtime-filters" aria-label={tr("工具分类")}>
        {categories.map(([id, label]) => (
          <button
            key={id}
            type="button"
            aria-pressed={category === id}
            onClick={() => setCategory(id)}
          >
            {label} <span>{runtimes.filter((r) => inCategory(r.id, id)).length}</span>
          </button>
        ))}
      </nav>
      <input
        aria-label={tr("搜索 Agent 工具")}
        placeholder={tr("搜索当前分类中的工具")}
        value={query}
        onChange={(e) => setQuery(e.target.value)}
      />
      {checkingUpdates && (
        <p className="field-hint" role="status">
          {tr("正在检查已安装工具，仍可浏览和配置。")}
        </p>
      )}
      {filtered.map((runtime) => (
        <RuntimeItem key={runtime.id} runtime={runtime} />
      ))}
      {!filtered.length && (
        <p className="service-empty">
          {query
            ? tr("没有匹配的工具。")
            : category === "updates"
              ? tr("暂未发现需要更新的工具。检查失败和版本未知的工具不会计入。")
              : tr("这个分类中暂时没有工具。")}
        </p>
      )}
      <div className="runtime-footer">
        <button
          className="text-button"
          type="button"
          disabled={!!working}
          onClick={() => void scan()}
        >
          {tr("重新检测本机")}
        </button>
      </div>
    </section>
  );
}
