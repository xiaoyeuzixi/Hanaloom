import { Check, FileDiff, Minus, Plus, Scan, X } from "lucide-react";
import { useContext, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import type { AgentSignal } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { ReviewContext } from "../workspace/TurnChanges";
import { type Agent, type AgentNetwork, activeMembers, agentLabel, phaseText } from "./agentMap";
import { type Camera, fit, pan, panoramaLayout, project, routesFor, zoom } from "./panorama";
import { SignalField } from "./SignalField";
import "./panorama.css";

type Props = {
  network: AgentNetwork;
  batch: AgentSignal[];
  moving: boolean;
  paused: boolean;
  selected?: string;
  onChoose: (agent: Agent) => void;
  compact?: boolean;
  replay?: boolean;
};

export function FlowPanorama({
  network,
  batch,
  moving,
  paused,
  selected,
  onChoose,
  compact,
  replay,
}: Props) {
  const { members } = network;
  const { runs } = useContext(ReviewContext);
  const surface = useRef<HTMLDivElement>(null);
  const [size, resize] = useState({ width: 0, height: 0 });
  const { width, height } = size;
  const [view, move] = useState<Camera>(fit);
  const drag = useRef<
    { id: number; x: number; y: number; view: Camera; moved: boolean } | undefined
  >(undefined);
  const [hover, highlight] = useState<string>();
  const layout = useMemo(
    () => panoramaLayout(members.length, width, height),
    [members.length, width, height],
  );
  const points = useMemo(
    () => layout.points.map((p) => project(p, view, width, height)),
    [layout, view, width, height],
  );
  const activity = useMemo(() => activeMembers(network, batch), [network, batch]);
  const routes = useMemo(() => routesFor(network, batch), [network, batch]);
  const changes = useMemo(
    () => members.map((a) => runs.get(a.run.id)?.filter((f) => !f.undone && !f.image) ?? []),
    [runs, members],
  );
  const edited = changes.filter((files) => files.length).length;
  const focus = members.findIndex((a) => a.id === (hover || selected));
  const agent = members[focus];
  const step = layout.step * view.scale;
  const showNames = step >= 62;
  const showIndex = step >= 32;
  const icon = Math.round(
    Math.max(6, Math.min(34, step * (showNames ? 0.47 : showIndex ? 0.48 : 0.64))),
  );
  const sizeLabel = `${Math.round(view.scale * 100)}%`;
  useLayoutEffect(() => {
    const el = surface.current;
    if (!el) return;
    const measure = () => resize({ width: el.clientWidth, height: el.clientHeight });
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    measure();
    const wheel = (event: WheelEvent) => {
      if (compact && !event.ctrlKey && !event.metaKey) return;
      event.preventDefault();
      const rect = el.getBoundingClientRect();
      const x = (event.clientX - rect.left) / rect.width - 0.5;
      const y = (event.clientY - rect.top) / rect.height - 0.5;
      const pixels =
        event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? rect.height : 1);
      move((v) =>
        zoom(
          v,
          Math.exp(-Math.max(-2, Math.min(2, pixels * (event.ctrlKey ? 0.009 : 0.002)))),
          x,
          y,
        ),
      );
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => {
      observer.disconnect();
      el.removeEventListener("wheel", wheel);
    };
  }, [compact]);
  function center(i: number) {
    const p = layout.points[i];
    if (!p || !width || !height) return;
    const scale = Math.min(8, Math.max(view.scale, 2, 112 / layout.step));
    move({ scale, x: (0.5 - p.x / width) * scale, y: (0.5 - p.y / height) * scale });
  }
  const files = changes[focus] ?? [];
  return (
    <div
      className="flow-canvas panorama"
      data-count={members.length}
      data-compact={!!compact}
      data-paused={paused}
    >
      <div className="panorama-head">
        <span className="panorama-meter" title={agent && nativeText(agent.run.message)}>
          {agent ? (
            <>
              <b>{agent.name}</b> · {phaseText[agent.phase]}
              {files.length > 0 && tr(" · {0} 个文件", files.length)}
            </>
          ) : (
            <>
              <b>
                {replay
                  ? tr("同期回放")
                  : moving
                    ? tr("正在交互")
                    : batch.length
                      ? tr("最近交互")
                      : tr("全员")}
              </b>
              <span>
                {batch.length
                  ? tr("{0} 人 · {1} 次", activity.size, batch.length)
                  : tr("{0} 人", members.length)}
              </span>
              {!!edited && (
                <span className="panorama-edits">
                  <FileDiff size={13} />
                  {edited} {tr("人有变更")}
                </span>
              )}
            </>
          )}
        </span>
        <div className="panorama-tools" role="toolbar" aria-label={tr("全景缩放")}>
          <button
            type="button"
            aria-label={tr("缩小")}
            title={tr("缩小")}
            disabled={view.scale <= 0.5}
            onClick={() => move((v) => zoom(v, 0.8))}
          >
            <Minus size={14} />
          </button>
          <button
            type="button"
            title={tr("恢复全景")}
            aria-label={tr("恢复全景，当前 {0}", sizeLabel)}
            onClick={() => move(fit)}
          >
            {sizeLabel}
          </button>
          <button
            type="button"
            aria-label={tr("放大")}
            title={tr("放大")}
            disabled={view.scale >= 8}
            onClick={() => move((v) => zoom(v, 1.25))}
          >
            <Plus size={14} />
          </button>
          <button
            type="button"
            aria-label={tr("适应画布")}
            title={tr("适应画布 · 0")}
            onClick={() => move(fit)}
          >
            <Scan size={14} />
          </button>
        </div>
      </div>
      <div
        ref={surface}
        className="panorama-surface"
        role="application"
        aria-label={tr("全员协作画布，滚轮缩放，拖动平移，双击成员聚焦，按 0 恢复全景")}
        data-scale={view.scale}
        data-x={view.x}
        data-y={view.y}
        onKeyDown={(e) => {
          if (e.key === "0" || e.key === "Home") move(fit);
          else if (e.key === "=" || e.key === "+") move((v) => zoom(v, 1.25));
          else if (e.key === "-") move((v) => zoom(v, 0.8));
          else if (e.key === "ArrowLeft") move((v) => pan(v, 0.1, 0));
          else if (e.key === "ArrowRight") move((v) => pan(v, -0.1, 0));
          else if (e.key === "ArrowUp") move((v) => pan(v, 0, 0.1));
          else if (e.key === "ArrowDown") move((v) => pan(v, 0, -0.1));
          else return;
          e.preventDefault();
        }}
        onPointerDown={(e) => {
          if (!e.isPrimary || e.button !== 0) return;
          drag.current = { id: e.pointerId, x: e.clientX, y: e.clientY, view, moved: false };
        }}
        onPointerMove={(e) => {
          const d = drag.current;
          if (!d || d.id !== e.pointerId || !(e.buttons & 1)) return;
          const x = e.clientX - d.x,
            y = e.clientY - d.y;
          if (!d.moved && Math.hypot(x, y) < 4) return;
          if (!d.moved) {
            e.currentTarget.setPointerCapture(e.pointerId);
            d.moved = true;
            highlight(undefined);
          }
          move(pan(d.view, x / width, y / height));
        }}
        onPointerUp={() => {
          drag.current = undefined;
        }}
        onPointerCancel={() => {
          drag.current = undefined;
        }}
        onDoubleClick={(e) => {
          if (e.target === e.currentTarget) move(fit);
        }}
      >
        <SignalField
          width={width}
          height={height}
          points={points}
          routes={routes}
          moving={moving}
          paused={paused}
          focus={focus < 0 ? undefined : focus}
        />
        {width > 0 &&
          height > 0 &&
          members.map((a, i) => {
            const p = points[i];
            if (!p) return null;
            const fileCount = changes[i]?.length ?? 0;
            const info = activity.get(a.id);
            const label = `${i + 1} · ${agentLabel(a)} · ${phaseText[a.phase]}${fileCount ? tr(" · 变更 {0} 个文件", fileCount) : ""}${info ? tr(" · 发出 {0} · 收到 {1}", info.sent, info.read) : ""}`;
            return (
              <button
                type="button"
                key={a.id}
                className="panorama-person"
                data-agent={a.id}
                data-phase={a.phase}
                data-changes={fileCount}
                data-active={!!info}
                data-detail={showNames}
                data-index={showIndex}
                aria-pressed={a.id === selected}
                aria-label={label}
                title={[label, ...(changes[i]?.slice(0, 5).map((f) => f.path) ?? [])].join("\n")}
                style={{
                  left: p.x,
                  top: p.y,
                  width: Math.min(156, layout.dx * view.scale * 0.93),
                  height: Math.min(84, layout.dy * view.scale * 0.95),
                }}
                onPointerEnter={() => {
                  if (!drag.current?.moved) highlight(a.id);
                }}
                onPointerLeave={() => highlight(undefined)}
                onFocus={(e) => {
                  if (!e.currentTarget.matches(":focus-visible")) return;
                  highlight(a.id);
                  if (p.x < icon || p.x > width - icon || p.y < icon || p.y > height - icon)
                    center(i);
                }}
                onBlur={() => highlight(undefined)}
                onDoubleClick={() => center(i)}
                onClick={() => onChoose(a)}
              >
                <span className="panorama-icon">
                  <AgentIcon runtime={a.run.member.runtime} size={icon} />
                  <i>
                    {icon > 16 &&
                      (a.phase === "done" ? (
                        <Check size={8} />
                      ) : a.phase === "error" ? (
                        <X size={8} />
                      ) : null)}
                  </i>
                  {!!fileCount && (
                    <span className="panorama-file">
                      <FileDiff size={Math.max(8, Math.min(13, icon * 0.5))} />
                    </span>
                  )}
                </span>
                {showIndex && (
                  <span className="panorama-name">
                    {showNames ? a.name : String(i + 1).padStart(2, "0")}
                  </span>
                )}
              </button>
            );
          })}
      </div>
    </div>
  );
}
