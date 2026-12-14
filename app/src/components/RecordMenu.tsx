import { Archive, Copy, Ellipsis, FolderOpen, RotateCcw, Trash2 } from "lucide-react";
import { createContext, type ReactNode, useContext, useRef } from "react";
import type { Project } from "../generated/contracts";
import { tr } from "../i18n.ts";
import { ContextMenu, type MenuAnchor } from "./ContextMenu";

type Target = {
  kind: "project" | "session";
  id: string;
  name: string;
  archived?: boolean;
  parent?: Project;
};
const recordNouns = {
  get project() {
    return tr("项目");
  },
  get session() {
    return tr("会话");
  },
} as const;
export type RecordMenuRequest = MenuAnchor & {
  target: Target;
  trigger: HTMLButtonElement;
};
export const RecordMenuContext = createContext<{
  trigger?: HTMLButtonElement;
  open: (request: RecordMenuRequest | null) => void;
} | null>(null);

export function RecordRow({
  target,
  disabled,
  className,
  children,
}: {
  target?: Target;
  disabled: boolean;
  className: string;
  children: ReactNode;
}) {
  const control = useContext(RecordMenuContext);
  const trigger = useRef<HTMLButtonElement>(null);
  const label = target && tr("管理{0}「{1}」", recordNouns[target.kind], target.name);
  const expanded = !!control?.trigger && control.trigger === trigger.current;
  const show = (point?: RecordMenuRequest["point"]) => {
    if (trigger.current && target && !disabled)
      control?.open({ target, trigger: trigger.current, point });
  };
  return (
    <fieldset
      aria-label={target?.name}
      className={`record-row ${className}`}
      onContextMenu={(e) => {
        e.preventDefault();
        show(e.clientX || e.clientY ? { x: e.clientX, y: e.clientY } : undefined);
      }}
      onKeyDown={(e) => {
        if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
          e.preventDefault();
          show();
        }
      }}
    >
      {children}
      {target && (
        <button
          type="button"
          ref={trigger}
          className="icon-button record-more"
          aria-label={label}
          title={label}
          aria-haspopup="menu"
          aria-expanded={expanded}
          aria-controls={expanded ? "library-record-menu" : undefined}
          disabled={disabled}
          onClick={() => (expanded ? control?.open(null) : show())}
        >
          <Ellipsis size={16} aria-hidden="true" />
        </button>
      )}
    </fieldset>
  );
}

export function RecordMenu({
  request,
  close,
  copy,
  openFolder,
  archive,
  remove,
}: {
  request: RecordMenuRequest;
  close: () => void;
  copy: () => void;
  openFolder: () => void;
  archive: () => void;
  remove: () => void;
}) {
  const { target, trigger } = request;
  const noun = recordNouns[target.kind];
  function choose(action: () => void) {
    trigger.focus({ preventScroll: true });
    action();
  }
  return (
    <ContextMenu
      anchor={request}
      id="library-record-menu"
      label={tr("{0}操作", noun)}
      close={close}
    >
      {target.kind === "project" && (
        <button role="menuitem" type="button" tabIndex={-1} onClick={() => choose(openFolder)}>
          <FolderOpen size={15} aria-hidden="true" />
          {tr("打开项目文件夹")}
        </button>
      )}
      {target.kind === "session" && (
        <button role="menuitem" type="button" tabIndex={-1} onClick={() => choose(copy)}>
          <Copy size={15} aria-hidden="true" />
          {tr("复制会话 ID")}
        </button>
      )}
      <button role="menuitem" type="button" tabIndex={-1} onClick={() => choose(archive)}>
        {target.archived || target.parent ? <RotateCcw size={15} /> : <Archive size={15} />}
        {target.parent
          ? tr("恢复所属项目「{0}」", target.parent.name)
          : `${target.archived ? tr("恢复") : tr("归档")}${noun}`}
      </button>
      <button
        className="destructive"
        role="menuitem"
        type="button"
        tabIndex={-1}
        onClick={() => choose(remove)}
      >
        <Trash2 size={15} />
        {tr("永久删除")}
        {noun}…
      </button>
    </ContextMenu>
  );
}
