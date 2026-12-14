import { X } from "lucide-react";
import { type ReactNode, useContext, useLayoutEffect, useRef } from "react";
import { tr } from "../../i18n.ts";
import { type FileTarget, fileMenuEvents, WorkspaceLinks } from "./fileMenu";

type Item = { id: string; label: string; title: string; icon: ReactNode; file?: FileTarget };

export function WorkspaceTabs({
  label,
  items,
  selected,
  select,
  close,
  action,
}: {
  label: string;
  items: Item[];
  selected?: string;
  select: (id: string) => void;
  close: (id: string) => void;
  action?: ReactNode;
}) {
  const bar = useRef<HTMLDivElement>(null);
  const links = useContext(WorkspaceLinks);
  useLayoutEffect(() => {
    const strip = bar.current;
    const tab = strip?.querySelector<HTMLElement>('[aria-selected="true"]');
    if (!strip || !tab || !selected) return;
    const item = tab.parentElement?.getBoundingClientRect();
    const bounds = strip.getBoundingClientRect();
    if (item && item.right > bounds.right) strip.scrollLeft += item.right - bounds.right;
    else if (item && item.left < bounds.left) strip.scrollLeft += item.left - bounds.left;
  }, [selected]);
  return (
    <div className="worktab-bar">
      <div role="tablist" aria-label={label} className="worktab-list" ref={bar}>
        {items.map((item, index) => (
          <div
            className="worktab"
            key={item.id}
            data-active={item.id === selected}
            {...(links && item.file
              ? fileMenuEvents(
                  item.file.path,
                  (request) => links.menu({ ...request, tabId: item.id }),
                  item.file.root,
                )
              : {})}
          >
            <button
              type="button"
              role="tab"
              aria-selected={item.id === selected}
              tabIndex={item.id === selected || (!selected && !index) ? 0 : -1}
              title={item.title}
              onClick={() => select(item.id)}
              onKeyDown={(e) => {
                const next = {
                  ArrowRight: (index + 1) % items.length,
                  ArrowLeft: (index + items.length - 1) % items.length,
                  Home: 0,
                  End: items.length - 1,
                }[e.key];
                if (e.key === "Delete") {
                  e.preventDefault();
                  close(item.id);
                }
                if (next === undefined) return;
                e.preventDefault();
                select(items[next]?.id ?? item.id);
                bar.current
                  ?.querySelectorAll<HTMLButtonElement>('[role="tab"]')
                  [next]?.focus({ preventScroll: true });
              }}
            >
              {item.icon}
              <span>{item.label}</span>
            </button>
            <button
              type="button"
              className="worktab-close"
              aria-label={tr("关闭 {0}", item.label)}
              title={tr("关闭 {0}", item.label)}
              onClick={() => close(item.id)}
            >
              <X size={12} />
            </button>
          </div>
        ))}
      </div>
      {action}
    </div>
  );
}
