import { getCurrentWindow } from "@tauri-apps/api/window";
import { ChevronLeft, ChevronRight, Copy, Minus, Square, X } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import type { Snapshot, View } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage, native } from "../../state/useApplication";

type Destination = { view: View; session: string | null };

export function useWindowHistory(snapshot: Snapshot | null | undefined) {
  const view = snapshot?.view;
  const session = view === "chat" ? (snapshot?.activeSessionId ?? null) : null;
  const [history, setHistory] = useState<{ pages: Destination[]; index: number }>({
    pages: [],
    index: -1,
  });
  const requested = useRef<number | undefined>(undefined);

  useEffect(() => {
    if (!view) return;
    const next = { view, session };
    const target = requested.current;
    requested.current = undefined;
    setHistory((state) => {
      const current = state.pages[state.index];
      if (current?.view === view && current.session === session) {
        return state;
      }
      const matches = (page: Destination | undefined) =>
        page?.view === view && page.session === session;
      if (target !== undefined && matches(state.pages[target])) return { ...state, index: target };
      const pages = [...state.pages.slice(0, state.index + 1), next].slice(-40);
      return { pages, index: pages.length - 1 };
    });
  }, [view, session]);
  return {
    back: history.pages[history.index - 1],
    forward: history.pages[history.index + 1],
    go(direction: "back" | "forward") {
      const index = history.index + (direction === "back" ? -1 : 1);
      if (history.pages[index]) requested.current = index;
    },
    cancel() {
      requested.current = undefined;
    },
  };
}

export function TitleBar({
  sidebarToggle,
  canBack,
  canForward,
  ready,
  go,
  onError,
}: {
  sidebarToggle: ReactNode;
  canBack: boolean;
  canForward: boolean;
  ready: boolean;
  go: (direction: "back" | "forward") => void;
  onError: (message: string) => void;
}) {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    if (!native) return;
    const window = getCurrentWindow();
    let active = true;
    function read() {
      void window.isMaximized().then(
        (value) => {
          if (active) setMaximized(value);
        },
        () => {},
      );
    }
    const events = window.onResized(read);
    void events.then(read, read);
    return () => {
      active = false;
      void events.then((stop) => stop()).catch(() => {});
    };
  }, []);
  if (!native) return null;

  const window = getCurrentWindow();
  const action = (operation: Promise<unknown>) =>
    void operation.catch((e) => onError(errorMessage(e)));
  return (
    <header className="window-titlebar">
      <nav className="window-history" aria-label={tr("应用导航")}>
        {sidebarToggle}
        <button
          type="button"
          title={tr("后退")}
          aria-label={tr("后退")}
          disabled={!canBack}
          onClick={() => go("back")}
        >
          <ChevronLeft size={15} aria-hidden="true" />
        </button>
        <button
          type="button"
          title={tr("前进")}
          aria-label={tr("前进")}
          disabled={!canForward}
          onClick={() => go("forward")}
        >
          <ChevronRight size={15} aria-hidden="true" />
        </button>
      </nav>
      <div className="window-drag-area" data-tauri-drag-region />
      <div className="window-caption-buttons">
        <button
          type="button"
          title={tr("最小化窗口")}
          aria-label={tr("最小化窗口")}
          onClick={() => action(window.minimize())}
        >
          <Minus size={14} aria-hidden="true" />
        </button>
        <button
          type="button"
          title={maximized ? tr("还原窗口") : tr("最大化窗口")}
          aria-label={maximized ? tr("还原窗口") : tr("最大化窗口")}
          onClick={() => action(window.toggleMaximize())}
        >
          {maximized ? (
            <Copy size={12} aria-hidden="true" />
          ) : (
            <Square size={12} aria-hidden="true" />
          )}
        </button>
        <button
          type="button"
          className="caption-close"
          title={tr("关闭窗口")}
          aria-label={tr("关闭窗口")}
          disabled={!ready}
          onClick={() => action(window.close())}
        >
          <X size={16} aria-hidden="true" />
        </button>
      </div>
    </header>
  );
}
