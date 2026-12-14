import { createContext, type KeyboardEvent, type MouseEvent } from "react";
import type { MenuAnchor } from "../../components/ContextMenu";

export type FileTarget = { path: string; root: string };
export type FileMenuRequest = MenuAnchor & FileTarget & { tabId?: string };
export type OpenFileMenu = (request: FileMenuRequest) => void;
export const WorkspaceLinks = createContext<{
  projectPath: string;
  open: (root: string, path: string) => void;
  menu: OpenFileMenu;
} | null>(null);

// 菜单始终绑定触发处的工作区和路径，后台标签不需要先被激活。
export function fileMenuEvents(path: string, open: OpenFileMenu, root = "project") {
  return {
    "aria-keyshortcuts": "Shift+F10",
    onContextMenu: (event: MouseEvent<HTMLElement>) => {
      if (!(event.target instanceof Element) || !event.currentTarget.contains(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      open({
        path,
        root,
        trigger:
          event.target.closest("button") ??
          event.currentTarget.querySelector("button") ??
          event.currentTarget,
        point: event.clientX || event.clientY ? { x: event.clientX, y: event.clientY } : undefined,
      });
    },
    onKeyDown: (event: KeyboardEvent<HTMLElement>) => {
      if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
      if (!(event.target instanceof HTMLElement) || !event.currentTarget.contains(event.target))
        return;
      event.preventDefault();
      event.stopPropagation();
      open({ path, root, trigger: event.target });
    },
  };
}
