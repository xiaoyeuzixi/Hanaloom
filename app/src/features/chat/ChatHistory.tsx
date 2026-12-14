import { ArrowDown } from "lucide-react";
import { type ReactNode, type RefObject, useId, useLayoutEffect, useRef, useState } from "react";
import { tr } from "../../i18n.ts";

export type MessageLocation = { sequence: number | null; before: number | null };

export function ChatHistory({
  children,
  follow,
  returnToLatestPage,
  location,
}: {
  children: ReactNode;
  follow?: RefObject<boolean>;
  returnToLatestPage?: () => void;
  location?: MessageLocation | null;
}) {
  const viewport = useRef<HTMLDivElement>(null);
  const reading = useRef<HTMLDivElement>(null);
  const localFollow = useRef(true);
  const pinned = follow ?? localFollow;
  const earlier = !!returnToLatestPage;
  const [away, setAway] = useState(false);
  const id = useId();
  const located = useRef<HTMLElement | null>(null);
  const locatedAt = useRef<MessageLocation | null | undefined>(null);
  const jumping = useRef(false);
  const frame = useRef<number | undefined>(undefined);
  const openedResult = useRef<HTMLElement | null>(null);

  // 旧页异步到达后只定位一次。后续轮询和用户滚动都保留阅读位置。
  useLayoutEffect(() => {
    const box = viewport.current;
    const target = location
      ? reading.current?.querySelector<HTMLElement>(
          `[data-history-sequence="${location.sequence ?? "goal"}"]`,
        )
      : null;
    if (!box?.clientHeight || (target === located.current && location === locatedAt.current))
      return;
    located.current?.removeAttribute("data-history-focus");
    located.current = target ?? null;
    locatedAt.current = location;
    if (!target) return;
    pinned.current = false;
    const details = target.closest("details");
    if (details) details.open = true;
    target.setAttribute("data-history-focus", "");
    target.tabIndex = -1;
    target.focus({ preventScroll: true });
    const bounds = target.getBoundingClientRect();
    const inset = Math.max(8, (box.clientHeight - bounds.height) / 2);
    box.scrollTop += bounds.top - box.getBoundingClientRect().top - inset;
  });

  useLayoutEffect(() => {
    const box = viewport.current;
    const content = reading.current;
    if (!box || !content) return;
    // 从较早页跳转时，等最新页实际渲染再贴底，忽略替换旧内容引起的滚动事件。
    if (!earlier && jumping.current) {
      jumping.current = false;
      pinned.current = true;
      box.scrollTop = box.scrollHeight;
    }
    // WebView 在缩放时会报告小数滚动位置，末尾允许一个像素的取整误差。
    let lastTop = box.scrollTop;
    const atEnd = () => box.scrollHeight - box.clientHeight - box.scrollTop <= 2;
    function interrupt() {
      if (frame.current === undefined) return;
      cancelAnimationFrame(frame.current);
      frame.current = undefined;
      pinned.current = atEnd();
    }
    function wheel(event: WheelEvent) {
      interrupt();
      if (event.deltaY < 0 && box && box.scrollTop > 0) pinned.current = false;
    }
    function scroll() {
      if (!box?.clientHeight || jumping.current) return;
      // 新消息改变 scrollHeight 的时刻，浏览器可能先派发 scroll，再通知尺寸变化。
      // 只有向上阅读才解除跟随，点击回到底部时不让动画中间帧打断它。
      const end = atEnd();
      if (frame.current === undefined) {
        if (end) pinned.current = !earlier;
        else if (box.scrollTop < lastTop) pinned.current = false;
      }
      lastTop = box.scrollTop;
      setAway(!end);
    }
    function resize() {
      if (!box?.clientHeight) return;
      if (pinned.current && !earlier && frame.current === undefined) {
        // 整份结果一次性到达时，从开头读。只定位最新一条，保留用户主动上翻的位置。
        const output = content?.querySelector<HTMLElement>(
          '.task-output:not(:has(~ .chat-message)) > .task-results[data-ready="true"]',
        )?.parentElement;
        if (output && output !== openedResult.current) {
          openedResult.current = output;
          box.scrollTop += output.getBoundingClientRect().top - box.getBoundingClientRect().top;
          pinned.current = atEnd();
        } else {
          box.scrollTop = box.scrollHeight;
        }
        lastTop = box.scrollTop;
      }
      setAway(!atEnd());
    }
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(box);
    observer.observe(content);
    box.addEventListener("scroll", scroll, { passive: true });
    box.addEventListener("wheel", wheel, { passive: true });
    box.addEventListener("pointerdown", interrupt);
    box.addEventListener("keydown", interrupt);
    return () => {
      observer.disconnect();
      if (frame.current !== undefined) cancelAnimationFrame(frame.current);
      frame.current = undefined;
      box.removeEventListener("scroll", scroll);
      box.removeEventListener("wheel", wheel);
      box.removeEventListener("pointerdown", interrupt);
      box.removeEventListener("keydown", interrupt);
    };
  }, [pinned, earlier]);

  return (
    <div className="chat-history-frame">
      <div id={id} className="chat-history" ref={viewport} tabIndex={-1}>
        <div className="chat-reading" ref={reading}>
          {children}
        </div>
      </div>
      {(away || earlier) && (
        <button
          type="button"
          className="chat-jump"
          aria-label={tr("回到最新消息")}
          title={tr("回到最新消息")}
          aria-controls={id}
          onMouseDown={(e) => e.preventDefault()}
          onClick={(e) => {
            const box = viewport.current;
            if (!box) return;
            if (e.detail === 0) box.focus({ preventScroll: true });
            jumping.current = earlier;
            pinned.current = true;
            returnToLatestPage?.();
            const reduced =
              document.documentElement.hasAttribute("data-reduced-motion") ||
              matchMedia("(prefers-reduced-motion: reduce)").matches;
            if (frame.current !== undefined) cancelAnimationFrame(frame.current);
            frame.current = undefined;
            if (earlier) return;
            if (reduced) {
              box.scrollTop = box.scrollHeight;
              return;
            }
            const from = box.scrollTop;
            const start = performance.now();
            // 仅点击时播放一次，每帧按最新高度落点，途中追加发言也能到达末尾。
            function step(now: number) {
              if (!box) return;
              const t = Math.max(0, Math.min(1, (now - start) / 260));
              const end = box.scrollHeight - box.clientHeight;
              box.scrollTop = from + (end - from) * (1 - (1 - t) ** 3);
              frame.current = t === 1 ? undefined : requestAnimationFrame(step);
            }
            frame.current = requestAnimationFrame(step);
          }}
        >
          <ArrowDown size={18} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
