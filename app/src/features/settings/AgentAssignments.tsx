import { Check, ChevronDown, Search } from "lucide-react";
import { useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import { useIntegrations } from "../../state/integrations";

export function AgentAssignments({
  value,
  onChange,
  disabled = false,
  draft = false,
  required = false,
}: {
  value: string[];
  onChange: (value: string[]) => void;
  disabled?: boolean;
  draft?: boolean;
  required?: boolean;
}) {
  const { runtimes, runtimeName, disabledRuntimes, scan } = useIntegrations();
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const entries = new Map(runtimes.map((r) => [r.id, r]));
  const ids = [...new Set([...entries.keys(), ...value])];
  const priority = (id: string) =>
    disabledRuntimes.includes(id) ? 2 : entries.get(id)?.runnable ? 0 : 1;
  const search = query.trim().toLowerCase();
  const filtered = ids
    .filter((id) => !search || `${runtimeName(id)} ${id}`.toLowerCase().includes(search))
    .sort((a, b) => priority(a) - priority(b));
  const picker = (
    <fieldset className="agent-assignments" disabled={disabled} aria-label="选择 Agent">
      <div className="assignment-heading">
        {draft && <strong>分配给 Agent</strong>}
        <span aria-live="polite">
          {!draft
            ? "勾选后立即生效"
            : value.length
              ? `已选 ${value.length} 个`
              : required
                ? "至少选择一个"
                : "未选择"}
        </span>
        {(ids.length > 6 || query) && (
          <label className="assignment-search">
            <Search size={14} aria-hidden="true" />
            <input
              type="search"
              aria-label="搜索要分配的 Agent"
              placeholder="搜索 Agent"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.nativeEvent.isComposing) e.preventDefault();
              }}
            />
          </label>
        )}
      </div>
      <div className="agent-assignment-grid">
        {filtered.map((id) => {
          const label = runtimeName(id);
          const status = disabledRuntimes.includes(id)
            ? "已停用"
            : !entries.get(id)?.installed
              ? "未安装"
              : "";
          return (
            <label className="agent-choice" key={id} title={label}>
              <AgentIcon runtime={id} size={18} />
              <span>
                {label}
                {status && <small>{status}</small>}
              </span>
              <span className="agent-check">
                <input
                  type="checkbox"
                  checked={value.includes(id)}
                  onChange={(e) =>
                    onChange(e.target.checked ? [...value, id] : value.filter((v) => v !== id))
                  }
                />
                <Check size={11} strokeWidth={3} aria-hidden="true" />
              </span>
            </label>
          );
        })}
      </div>
      {!ids.length ? (
        <button type="button" className="text-button" onClick={() => void scan()}>
          重新检测 Agent
        </button>
      ) : (
        !filtered.length && (
          <p className="field-hint" role="status">
            没有匹配的 Agent。
          </p>
        )
      )}
    </fieldset>
  );
  if (draft) return picker;
  const names = value.map(runtimeName);
  return (
    <details className="service-agents" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>
        <span>用于哪些 Agent</span>
        <span className="service-usage" title={names.join("、")}>
          {names.length > 2
            ? `${names.slice(0, 2).join("、")} 等 ${names.length} 个`
            : names.join("、") || "尚未分配"}
        </span>
        <ChevronDown size={15} aria-hidden="true" />
      </summary>
      {open && picker}
    </details>
  );
}
