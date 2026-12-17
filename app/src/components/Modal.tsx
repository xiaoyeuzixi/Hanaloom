import { type LucideIcon, X } from "lucide-react";
import { type ReactNode, useId, useLayoutEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { tr } from "../i18n.ts";

export function Modal({
  title,
  status,
  children,
  onClose,
  className,
  icon: Icon,
  tone,
}: {
  title: string;
  status?: string;
  children: ReactNode;
  onClose: () => void;
  className?: string;
  icon?: LucideIcon;
  tone?: "warning" | "danger";
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useLayoutEffect(() => {
    const dialog = ref.current;
    const trigger = document.activeElement;
    // 确认框先读标题，避免打开时连续按下回车误触操作。表单可直接输入。
    const initial = dialog?.querySelector<HTMLElement>(
      ".prompt-dialog > form :is(input, textarea):enabled, .prompt-dialog > .dialog-body textarea:enabled",
    );
    if (initial) initial.autofocus = true;
    dialog?.showModal();
    // 显式关闭原生模态层，嵌套弹窗退出时焦点交还给上一层触发器。
    return () => {
      dialog?.close();
      if (trigger instanceof HTMLElement && trigger.isConnected)
        trigger.focus({ preventScroll: true });
    };
  }, []);
  // 固定到窗口根节点，避免聊天分栏或折叠区域改变弹窗的定位基准。
  return createPortal(
    <dialog
      ref={ref}
      className={["modal", Icon && "prompt-dialog", className].filter(Boolean).join(" ")}
      data-tone={tone}
      aria-labelledby={titleId}
      onCancel={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }}
    >
      <header className="modal-header">
        {Icon && <Icon className="dialog-icon" size={24} strokeWidth={1.8} aria-hidden="true" />}
        <h2 id={titleId} tabIndex={Icon ? -1 : undefined}>
          {title}
        </h2>
        {status !== undefined && (
          <span className="modal-status" role="status" aria-live="polite" title={status}>
            {status}
          </span>
        )}
        <button type="button" className="icon-button" aria-label={tr("关闭")} onClick={onClose}>
          <X size={16} aria-hidden="true" />
        </button>
      </header>
      {children}
    </dialog>,
    document.body,
  );
}
