import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ArrowLeft, ArrowRight, CornerDownLeft, Globe, Plus, RotateCw } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { BrowserBounds, BrowserCommand, BrowserPage } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { WorkspaceTabs } from "./WorkspaceTabs";

let sequence = Date.now() * 1000;
function layout(sessionId: string, bounds: BrowserBounds | null) {
  return invoke("browser_layout", { sessionId, sequence: ++sequence, bounds });
}

export function BrowserPane({ session, controllable }: { session: string; controllable: boolean }) {
  const [page, setPage] = useState<BrowserPage | null>(null);
  const [address, setAddress] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const area = useRef<HTMLDivElement>(null);
  const alive = useRef(false);
  const version = useRef(0);
  const lastTab = useRef<string | undefined>(undefined);
  const apply = useCallback((state: BrowserPage | null) => {
    setPage(state);
    if (state?.targetId !== lastTab.current || document.activeElement !== input.current)
      setAddress(state?.url === "about:blank" ? "" : (state?.url ?? ""));
    lastTab.current = state?.targetId;
  }, []);
  useEffect(() => {
    alive.current = true;
    let active = true;
    function read() {
      const request = ++version.current;
      void invoke<BrowserPage | null>("browser_page", {
        sessionId: session,
        action: { kind: "state" },
      })
        .then((s) => {
          if (active && request === version.current) apply(s);
        })
        .catch((e) => {
          if (active) setError(errorMessage(e));
        });
    }
    const subscription = listen<string>("browser-page-changed", (e) => {
      if (e.payload === session) read();
    });
    const linkErrors = listen<[string, string]>("browser-link-error", (e) => {
      if (active && e.payload[0] === session) setError(e.payload[1]);
    });
    void subscription.then(read).catch((e) => {
      if (active) setError(errorMessage(e));
    });
    return () => {
      active = false;
      alive.current = false;
      void subscription.then((off) => off()).catch(() => {});
      void linkErrors.then((off) => off()).catch(() => {});
    };
  }, [session, apply]);
  // 原生子窗口在 DOM 之上。弹窗或菜单打开期间隐藏网页，关闭后恢复同一页。
  useLayoutEffect(() => {
    const host = area.current;
    if (!host) return;
    let frame = 0;
    let previous = "";
    let active = true;
    const measure = () => {
      const rect = host.getBoundingClientRect();
      const scale = window.devicePixelRatio || 1;
      const blocked =
        document.hidden ||
        document.querySelector(
          '.workspace-resizing, dialog[open], :popover-open, [role="listbox"], [role="menu"]',
        );
      const bounds =
        !blocked && rect.width && rect.height
          ? {
              x: Math.round(rect.left * scale),
              y: Math.round(rect.top * scale),
              width: Math.round(rect.width * scale),
              height: Math.round(rect.height * scale),
            }
          : null;
      const key = JSON.stringify(bounds);
      if (key === previous) return;
      previous = key;
      void layout(session, bounds).catch((e) => {
        if (active) setError(errorMessage(e));
      });
    };
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    };
    measure();
    const size = new ResizeObserver(schedule);
    size.observe(host);
    const overlays = new MutationObserver(schedule);
    overlays.observe(document.body, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["open", "hidden", "class"],
    });
    window.addEventListener("resize", schedule);
    document.addEventListener("scroll", schedule, true);
    document.addEventListener("toggle", schedule, true);
    document.addEventListener("visibilitychange", schedule);
    return () => {
      active = false;
      size.disconnect();
      overlays.disconnect();
      cancelAnimationFrame(frame);
      window.removeEventListener("resize", schedule);
      document.removeEventListener("scroll", schedule, true);
      document.removeEventListener("toggle", schedule, true);
      document.removeEventListener("visibilitychange", schedule);
      void layout(session, null).catch(() => {});
    };
  }, [session]);
  async function act(action: BrowserCommand) {
    setBusy(true);
    setError("");
    const request = ++version.current;
    try {
      const result = await invoke<BrowserPage | null>("browser_page", {
        sessionId: session,
        action,
      });
      if (alive.current && request === version.current) apply(result);
    } catch (e) {
      if (alive.current) setError(errorMessage(e));
    } finally {
      if (alive.current) setBusy(false);
    }
  }
  return (
    <div className="workspace-browser">
      {page && (
        <WorkspaceTabs
          label={tr("网页标签")}
          selected={page.targetId}
          items={page.tabs.map((t) => {
            const label = t.url === "about:blank" || !t.url ? tr("新标签页") : t.title || t.url;
            return { id: t.id, label, title: t.url || label, icon: <Globe size={13} /> };
          })}
          select={(id) => void act({ kind: "selectTab", id })}
          close={(id) => void act({ kind: "closeTab", id })}
          action={
            <button
              type="button"
              className="icon-button small"
              aria-label={tr("新建网页标签")}
              title={tr("新建网页标签")}
              disabled={busy}
              onClick={async () => {
                await act({ kind: "newTab" });
                input.current?.focus();
              }}
            >
              <Plus size={15} />
            </button>
          }
        />
      )}
      <form
        className="workspace-address"
        onSubmit={(e) => {
          e.preventDefault();
          const url = address.trim();
          if (url && !busy) {
            input.current?.blur();
            void act({
              kind: "open",
              url: /^[a-z][a-z\d+.-]*:\/\//i.test(url) ? url : `https://${url}`,
            });
          }
        }}
      >
        <Globe size={14} />
        <input
          ref={input}
          aria-label={tr("网页地址")}
          placeholder={tr("输入网页地址")}
          value={address}
          onChange={(e) => setAddress(e.target.value)}
        />
        <button
          className="icon-button small"
          type="submit"
          disabled={!address.trim() || busy}
          aria-label={tr("打开网页")}
          title={tr("打开网页")}
        >
          <CornerDownLeft size={14} />
        </button>
      </form>
      {page && (
        <div className="workspace-browser-tools">
          <button
            className="icon-button small"
            type="button"
            disabled={!page.canBack || busy}
            aria-label={tr("后退")}
            onClick={() => void act({ kind: "back" })}
          >
            <ArrowLeft size={14} />
          </button>
          <button
            className="icon-button small"
            type="button"
            disabled={!page.canForward || busy}
            aria-label={tr("前进")}
            onClick={() => void act({ kind: "forward" })}
          >
            <ArrowRight size={14} />
          </button>
          <button
            className="icon-button small"
            type="button"
            disabled={busy}
            aria-label={tr("刷新网页")}
            onClick={() => void act({ kind: "reload" })}
          >
            <RotateCw size={13} />
          </button>
          <span title={page.title}>{page.title}</span>
          {controllable && (
            <button
              className="text-button"
              type="button"
              disabled={busy || !page.url || page.url === "about:blank"}
              title={page.member ?? undefined}
              onClick={() => void act({ kind: page.agentEnabled ? "takeControl" : "giveControl" })}
            >
              {page.agentEnabled ? tr("我来接管") : tr("交给 Agent")}
            </button>
          )}
        </div>
      )}
      {error && (
        <p className="workspace-note" role="alert">
          {error}
        </p>
      )}
      <div className="workspace-browser-surface" ref={area}>
        {!page && (
          <div className="workspace-empty">
            <Globe size={25} />
            <p>{busy ? tr("正在打开网页…") : tr("输入网址，或在聊天中说「打开」并附上网址")}</p>
          </div>
        )}
      </div>
    </div>
  );
}
