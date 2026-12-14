import { type ReactNode, useId, useState } from "react";
import { tr } from "../../i18n.ts";

type NamedSkill = { id: string; name: string };

export function SkillList<T extends NamedSkill>({
  items,
  busy,
  title,
  controls,
  action,
  apply,
  children,
}: {
  items: T[];
  busy: boolean;
  title?: string;
  controls?: ReactNode;
  action: string;
  apply: (items: T[]) => void;
  children: (item: T, rowId: string) => ReactNode;
}) {
  const listId = useId();
  const [selected, setSelected] = useState(() => new Set<string>());
  const checked = items.filter((item) => selected.has(item.id));
  // 移除、安装或刷新后，重新出现的同名项目不继承先前的选择。
  if (checked.length !== selected.size) setSelected(new Set(checked.map((item) => item.id)));
  return (
    <div className="skill-list">
      {title && (items.length > 0 || controls) && (
        <header className="skill-list-heading">
          <label>
            <input
              type="checkbox"
              aria-label={tr("全选{0}", title)}
              disabled={busy || !items.length}
              checked={items.length > 0 && checked.length === items.length}
              ref={(input) => {
                if (input)
                  input.indeterminate = checked.length > 0 && checked.length < items.length;
              }}
              onChange={(e) => setSelected(new Set(e.target.checked ? items.map((i) => i.id) : []))}
            />
            {tr("全选")}
          </label>
          <h4 className="skill-group-title">
            {title} <small>{items.length}</small>
          </h4>
          {controls}
          <button
            type="button"
            className="text-button"
            disabled={busy || !checked.length}
            onClick={() => apply(checked)}
          >
            {action}
            {checked.length > 0 && ` (${checked.length})`}
          </button>
        </header>
      )}
      {items.map((item, index) => {
        const rowId = `${listId}-${index}`;
        return (
          <article className="extension-item" key={item.id}>
            {title && (
              <input
                id={rowId}
                type="checkbox"
                aria-describedby={`${rowId}-detail`}
                disabled={busy}
                checked={selected.has(item.id)}
                onChange={(e) => {
                  const ids = new Set(selected);
                  if (e.target.checked) ids.add(item.id);
                  else ids.delete(item.id);
                  setSelected(ids);
                }}
              />
            )}
            {children(item, rowId)}
          </article>
        );
      })}
    </div>
  );
}
