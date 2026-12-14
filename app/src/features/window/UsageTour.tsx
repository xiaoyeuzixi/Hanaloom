import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp } from "lucide-react";
import { useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { tr } from "../../i18n.ts";
import "./usage-guide.css";

const preference = "hanaloom.usage-tour.seen";

export function shouldShowUsageTour() {
  try {
    return localStorage.getItem(preference) !== "yes";
  } catch {
    return true;
  }
}

export function rememberUsageTour() {
  try {
    localStorage.setItem(preference, "yes");
  } catch {
    // 窗口缓存不可用时，本次仍可正常结束引导。
  }
}

const topics = [
  [
    "models",
    "选择 Agent 与模型",
    "在这里选择 Agent、模型和思考强度。点调节图标，可以预设会话提示词，选择技能和 MCP。",
  ],
  [
    "message",
    "开始一条会话",
    "说说你想做什么，也可以让 Agent 为当前项目建队。按 Enter 发送，按 Shift + Enter 换行。",
  ],
  [
    "new-chat",
    "新建会话",
    "在新会话里选择 Agent 和模型，设置提示词。需要处理文件时，可以关联项目目录。",
  ],
  [
    "new-task",
    "发起团队任务",
    "找灵感选头脑风暴，想听建议选讨论方案，确定后还要动手选讨论后制作。只保存任务时不会启动成员。",
  ],
  ["teams", "创建和复用团队", "在这里批量添加成员，统一设置团队提示词，也可以为每位成员单独填写。"],
  ["workspace", "查看文件、变更与网页", "打开会话侧栏，在聊天旁查看项目文件、修改和浏览器。"],
  ["settings", "连接工具与服务", "在设置中安装 Agent，添加模型供应商，管理技能、MCP 和内置工具。"],
  [
    "navigation",
    "展开侧栏",
    "展开后可以新建会话、发起任务、管理团队，或在设置中添加模型、技能和 MCP。",
  ],
] as const;
const arrows = { above: ArrowDown, below: ArrowUp, left: ArrowRight, right: ArrowLeft };
type Side = keyof typeof arrows;
type Placement = {
  left: number;
  top: number;
  offset: number;
  side?: Side;
  focus?: { left: number; top: number; width: number; height: number };
};

function findAnchor(key: string) {
  return [...document.querySelectorAll<HTMLElement>(`[data-guide="${key}"]`)].find((element) => {
    const bounds = element.getBoundingClientRect();
    return (
      element.checkVisibility({ visibilityProperty: true, opacityProperty: true }) &&
      bounds.width > 0 &&
      bounds.height > 0 &&
      bounds.right > 0 &&
      bounds.left < window.innerWidth &&
      bounds.bottom > 0 &&
      bounds.top < window.innerHeight
    );
  });
}

// 从任意页面重看都保留当前会话、草稿和侧栏状态，只介绍此时能看到的入口。
function visibleSteps() {
  const chat = findAnchor("message");
  const sidebar = findAnchor("settings");
  const steps = topics.filter(([key]) => {
    if (key === "new-chat" && chat) return false;
    if (key === "navigation" && sidebar) return false;
    return !!findAnchor(key);
  });
  return steps.length ? steps : [topics[7]];
}

function position(card: HTMLElement, anchor: HTMLElement | undefined): Placement {
  const margin = 12;
  const { offsetWidth: width, offsetHeight: height } = card;
  const w = window.innerWidth;
  const h = window.innerHeight;
  const clamp = (value: number, max: number) => Math.max(margin, Math.min(value, max));
  const center = {
    left: clamp((w - width) / 2, w - width),
    top: clamp((h - height) / 2, h - height),
  };
  if (!anchor) return { ...center, offset: 0 };
  const bounds = anchor.getBoundingClientRect();
  const left = Math.max(2, bounds.left - 5);
  const top = Math.max(2, bounds.top - 5);
  const right = Math.min(w - 2, bounds.right + 5);
  const bottom = Math.min(h - 2, bounds.bottom + 5);
  const focus = { left, top, width: right - left, height: bottom - top };
  const x = (left + right) / 2;
  const y = (top + bottom) / 2;
  const gap = 24;
  const horizontal = clamp(y - height / 2, h - height - margin);
  const vertical = clamp(x - width / 2, w - width - margin);
  if (right + gap + width <= w - margin)
    return { focus, left: right + gap, top: horizontal, side: "right", offset: y - horizontal };
  if (top - gap - height >= margin)
    return { focus, left: vertical, top: top - gap - height, side: "above", offset: x - vertical };
  if (bottom + gap + height <= h - margin)
    return { focus, left: vertical, top: bottom + gap, side: "below", offset: x - vertical };
  if (left - gap - width >= margin)
    return {
      focus,
      left: left - gap - width,
      top: horizontal,
      side: "left",
      offset: y - horizontal,
    };
  return { ...center, focus, offset: 0 };
}

export function UsageTour({
  reducedMotion,
  onClose,
  onGuide,
}: {
  reducedMotion: boolean;
  onClose: () => void;
  onGuide: () => void;
}) {
  const [steps] = useState(visibleSteps);
  const [step, setStep] = useState(0);
  const [placement, setPlacement] = useState<Placement>();
  const [key, title, text] = steps[step] ?? topics[0];
  const dialog = useRef<HTMLDialogElement>(null);
  const card = useRef<HTMLElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const titleId = useId();
  const descriptionId = useId();
  useLayoutEffect(() => {
    const element = dialog.current;
    const trigger = document.activeElement;
    element?.showModal();
    return () => {
      element?.close();
      if (trigger instanceof HTMLElement && trigger.isConnected)
        trigger.focus({ preventScroll: true });
    };
  }, []);
  useLayoutEffect(() => {
    const popup = card.current;
    if (!popup) return;
    const update = () => setPlacement(position(popup, findAnchor(key)));
    update();
    heading.current?.focus({ preventScroll: true });
    const observer = new ResizeObserver(update);
    observer.observe(popup);
    const target = findAnchor(key);
    if (target) observer.observe(target);
    window.addEventListener("resize", update);
    document.addEventListener("scroll", update, true);
    document.addEventListener("transitionend", update);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", update);
      document.removeEventListener("scroll", update, true);
      document.removeEventListener("transitionend", update);
    };
  }, [key]);
  const Arrow = placement?.side && arrows[placement.side];
  const last = step === steps.length - 1;
  return createPortal(
    <dialog
      ref={dialog}
      className="usage-tour"
      aria-labelledby={titleId}
      aria-describedby={descriptionId}
      data-reduced={reducedMotion}
      data-unanchored={!placement?.focus}
      onKeyDown={(event) => {
        if (event.altKey || event.ctrlKey || event.metaKey) return;
        if (event.key === "ArrowLeft" && step > 0) setStep(step - 1);
        else if (event.key === "ArrowRight" && !last) setStep(step + 1);
        else return;
        event.preventDefault();
      }}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
    >
      {placement?.focus && (
        <div className="usage-tour-focus" aria-hidden="true" style={placement.focus} />
      )}
      <section
        ref={card}
        className="usage-tour-card"
        style={placement ? { left: placement.left, top: placement.top } : { opacity: 0 }}
      >
        {Arrow && placement && (
          <Arrow
            aria-hidden="true"
            className="usage-tour-arrow"
            data-side={placement.side}
            size={20}
            style={
              placement.side === "left" || placement.side === "right"
                ? { top: placement.offset }
                : { left: placement.offset }
            }
          />
        )}
        <small className="usage-tour-step">
          {tr("界面引导 ·")} {step + 1} / {steps.length}
          <span className="usage-tour-progress" aria-hidden="true">
            {steps.map(([id], index) => (
              <span key={id} data-active={index === step} />
            ))}
          </span>
        </small>
        <h2 id={titleId} ref={heading} tabIndex={-1}>
          {tr(title)}
        </h2>
        <p id={descriptionId}>{tr(text)}</p>
        <div className="usage-tour-actions">
          <button type="button" className="text-button" onClick={onGuide}>
            {tr("使用指南")}
          </button>
          {!last && (
            <button type="button" className="text-button" onClick={onClose}>
              {tr("跳过")}
            </button>
          )}
          {step > 0 && (
            <button type="button" className="secondary" onClick={() => setStep(step - 1)}>
              {tr("上一步")}
            </button>
          )}
          <button
            type="button"
            className="primary"
            onClick={() => (last ? onClose() : setStep(step + 1))}
          >
            {last ? tr("完成") : tr("下一步")}
          </button>
        </div>
      </section>
    </dialog>,
    document.body,
  );
}
