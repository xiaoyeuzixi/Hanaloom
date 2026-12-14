import { type ReactNode, useLayoutEffect, useRef } from "react";

export type MenuAnchor = {
  trigger: HTMLElement;
  point?: { x: number; y: number };
};

export function ContextMenu({
  anchor: { trigger, point },
  id,
  label,
  close,
  children,
}: {
  anchor: MenuAnchor;
  id: string;
  label: string;
  close: () => void;
  children: ReactNode;
}) {
  const panel = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const menu = panel.current;
    if (!menu) return;
    // 顶层菜单独立于滚动区域，靠近窗口底边时向上打开。
    menu.showPopover();
    const rect = trigger.getBoundingClientRect();
    const x = point?.x ?? rect.left;
    const bottom = point?.y ?? rect.bottom;
    const above = (point?.y ?? rect.top) - menu.offsetHeight - 3;
    const y = bottom + 3 + menu.offsetHeight <= window.innerHeight - 6 ? bottom + 3 : above;
    menu.style.left = `${Math.max(6, Math.min(x, window.innerWidth - menu.offsetWidth - 6))}px`;
    menu.style.top = `${Math.max(6, y)}px`;
    menu.querySelector<HTMLButtonElement>("button:enabled")?.focus({ preventScroll: true });
    const outside = (e: PointerEvent) => {
      if (e.target instanceof Node && !menu.contains(e.target) && !trigger.contains(e.target))
        close();
    };
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
    document.addEventListener("scroll", close, true);
    return () => {
      menu.hidePopover();
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("blur", close);
      window.removeEventListener("resize", close);
      document.removeEventListener("scroll", close, true);
    };
  }, [trigger, point, close]);

  return (
    <div
      ref={panel}
      id={id}
      role="menu"
      popover="manual"
      className="record-menu"
      aria-label={label}
      onKeyDown={(e) => {
        if (e.key === "Escape" || e.key === "Tab") {
          if (e.key === "Escape") e.preventDefault();
          trigger.focus({ preventScroll: true });
          close();
          return;
        }
        const buttons = Array.from(
          e.currentTarget.querySelectorAll<HTMLButtonElement>("button:enabled"),
        );
        const current = buttons.indexOf(document.activeElement as HTMLButtonElement);
        const index = {
          ArrowDown: (current + 1) % buttons.length,
          ArrowUp: (current + buttons.length - 1) % buttons.length,
          Home: 0,
          End: buttons.length - 1,
        }[e.key];
        if (index !== undefined) {
          e.preventDefault();
          buttons[index]?.focus();
        }
      }}
    >
      {children}
    </div>
  );
}
