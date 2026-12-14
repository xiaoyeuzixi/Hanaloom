import { X } from "lucide-react";
import { type ReactNode, useId, useLayoutEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { tr } from "../i18n.ts";

export function Modal({
  title,
  status,
  children,
  onClose,
  className,
}: {
  title: string;
  status?: string;
  children: ReactNode;
  onClose: () => void;
  className?: string;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useLayoutEffect(() => {
    const dialog = ref.current;
    const trigger = document.activeElement;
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
      className={className ? `modal ${className}` : "modal"}
      aria-labelledby={titleId}
      onCancel={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }}
    >
      <header className="modal-header">
        <h2 id={titleId}>{title}</h2>
        {status !== undefined && (
          <span className="modal-status" role="status" aria-live="polite" title={status}>
            {status}
          </span>
        )}
        <button type="button" className="icon-button" aria-label={tr("关闭")} onClick={onClose}>
          <X size={18} />
        </button>
      </header>
      {children}
    </dialog>,
    document.body,
  );
}
