import { memo, useLayoutEffect, useRef } from "react";
import { useLocale } from "../../appearance";
import { tr } from "../../i18n.ts";
import type { Point, Route } from "./panorama";

type Props = {
  width: number;
  height: number;
  points: Point[];
  routes: Route[];
  moving: boolean;
  paused: boolean;
  focus?: number;
};

/** 每束都沿真实端点流动，近边缘的弧线向画面内侧收拢。 */
function curve(a: Point, b: Point, seed: number, span: number, height: number) {
  const dx = b.x - a.x,
    dy = b.y - a.y;
  const length = Math.max(1, Math.hypot(dx, dy));
  const cross = Math.abs(dx) > span * 0.21;
  const bend = Math.min(span * 0.105, length * 0.32) * (0.54 + 0.46 * Math.sin(seed * 13.21));
  const sway = cross
    ? (-dy * bend) / length
    : (a.x < span / 2 ? 1 : -1) * Math.min(length * 0.46, span * 0.16);
  const rise = Math.min(
    (height - Math.max(a.y, b.y)) * 0.63,
    Math.max(-Math.min(a.y, b.y) * 0.63, (dx * bend) / length),
  );
  return (u: number) => {
    const t = u * u * (3 - 2 * u);
    const arc = Math.sin(Math.PI * u);
    return {
      x: a.x + dx * (cross ? u : t) + sway * arc,
      y: a.y + dy * (cross ? t : u) + rise * arc,
    };
  };
}

/** 用透明渐变和多层纤维预绘光梭，尾端自然消散。两套主题只在需要时各创建一次。 */
const brushes = new Map<boolean, HTMLCanvasElement>();
function brush(dark: boolean) {
  const ready = brushes.get(dark);
  if (ready) return ready;
  const tile = document.createElement("canvas");
  tile.width = 288;
  tile.height = 72;
  const c = tile.getContext("2d");
  if (!c) return tile;
  const g = c.createLinearGradient(0, 0, 261, 0);
  g.addColorStop(0, "#476bff00");
  g.addColorStop(0.33, dark ? "#3e70ff3f" : "#2853e742");
  g.addColorStop(0.68, dark ? "#199cffab" : "#1375fd96");
  g.addColorStop(0.91, dark ? "#6cecff" : "#08b8f5");
  g.addColorStop(1, dark ? "#ffffff" : "#075fe7");
  c.strokeStyle = g;
  c.lineCap = "round";
  for (let j = -15; j <= 15; j++) {
    const z = j / 15;
    c.beginPath();
    for (let i = 0; i <= 72; i++) {
      const u = i / 72;
      const wave = Math.sin(u * Math.PI) * (1 - u) ** 0.22;
      const tilt = u * 8.6 + 0.93;
      const y =
        36 +
        wave *
          (Math.sin(tilt) * z * 16 +
            Math.cos(tilt) * (z * z - 0.42) * 17 +
            Math.cos(tilt * 1.12) * 6);
      c.lineTo(260 * u, y);
    }
    c.globalAlpha = 0.25 + 0.25 * Math.abs(z) ** 5;
    c.lineWidth = 1.35;
    c.stroke();
  }
  c.globalAlpha = 1;
  const mist = c.createRadialGradient(256, 36, 0, 256, 36, 28);
  mist.addColorStop(0, "#ffffff");
  mist.addColorStop(0.1, dark ? "#bdffff" : "#47cfff");
  mist.addColorStop(0.28, dark ? "#30caff99" : "#039fff72");
  mist.addColorStop(1, "#237dff00");
  c.fillStyle = mist;
  c.fillRect(228, 8, 56, 56);
  brushes.set(dark, tile);
  return tile;
}

/** 所有真实收发共用一个画布与时钟。收包时间按序号保留，滚轮、移动和新回执不会重播旧光束。 */
function Field({ width, height, points, routes, moving, paused, focus }: Props) {
  useLocale();
  const canvas = useRef<HTMLCanvasElement>(null);
  const layer = useRef<HTMLCanvasElement | null>(null);
  const clock = useRef({ elapsed: 0, starts: new Map<number, number>() });
  useLayoutEffect(() => {
    const el = canvas.current;
    const ctx = el?.getContext("2d");
    if (!el || !ctx || width < 1 || height < 1) return;
    const density = Math.min(2, window.devicePixelRatio, Math.sqrt(2300000 / (width * height)));
    const w = Math.round(width * density);
    const h = Math.round(height * density);
    if (el.width !== w || el.height !== h) {
      el.width = w;
      el.height = h;
    }
    ctx.setTransform(density, 0, 0, density, 0, 0);
    const root = document.documentElement;
    const media = matchMedia("(prefers-reduced-motion: reduce)");
    const timeline = clock.current;
    const starts = new Map<number, number>();
    const tracks = routes.flatMap(({ from, to, count, event }) => {
      const a = points[from];
      const b = points[to];
      if (!a || !b) return [];
      const sequence = event.sequence;
      const started = timeline.starts.get(sequence) ?? timeline.elapsed - (paused ? 690 : 0);
      if (moving) starts.set(sequence, started);
      const at = curve(a, b, from * 19 + to * 31, width, height);
      const strong = focus === undefined || from === focus || to === focus;
      const path = new Path2D();
      const sections = Math.min(
        68,
        Math.max(16, Math.round(Math.hypot(a.x - b.x, a.y - b.y) / 12)),
      );
      for (let i = 0; i <= sections; i++) {
        const p = at(i / sections);
        path.lineTo(p.x, p.y);
      }
      const length = Math.hypot(a.x - b.x, a.y - b.y);
      const delay = routes.length < 6 ? 0 : ((sequence * 0.61803398875) % 1) * 485;
      return [{ at, path, started, strong, sequence, count, b, length, delay, kind: event.kind }];
    });
    timeline.starts = starts;
    layer.current ??= document.createElement("canvas");
    const backing = layer.current;
    if (backing.width !== w || backing.height !== h) {
      backing.width = w;
      backing.height = h;
    }
    const base = backing.getContext("2d");
    if (!base) return;
    const airy = Math.min(1, 5 / Math.sqrt(Math.max(1, tracks.length)));
    let dark = root.dataset.theme === "dark";
    const backdrop = () => {
      dark = root.dataset.theme === "dark";
      base.setTransform(density, 0, 0, density, 0, 0);
      base.clearRect(0, 0, width, height);
      base.lineCap = "round";
      const tint = base.createLinearGradient(0, 0, width, height * 0.26);
      tint.addColorStop(0, dark ? "#598aff" : "#4767ed");
      tint.addColorStop(0.48, dark ? "#60dbfc" : "#168ede");
      tint.addColorStop(1, dark ? "#698dff" : "#584ecf");
      for (const { path, strong, count, kind, at, sequence, length } of tracks) {
        const intensity = strong ? airy : 0.045;
        base.strokeStyle = kind === "result" ? (dark ? "#57dec7" : "#009e88") : tint;
        base.globalAlpha = intensity * (dark ? 0.57 : 0.4);
        base.lineWidth =
          (tracks.length < 38 ? 1.15 : 0.88) * Math.min(1.7, 1 + Math.log2(count) * 0.22);
        base.stroke(path);
        if (!strong || tracks.length > 38) continue;
        const extent = Math.min(length * 0.1, 28, 64 / Math.sqrt(tracks.length));
        const strands = tracks.length < 9 ? 15 : 5;
        base.globalAlpha = 0.15 * intensity;
        base.lineWidth = 0.7;
        for (let j = -strands; j <= strands; j++) {
          const z = j / strands;
          base.beginPath();
          for (let k = 0; k <= 54; k++) {
            const r = k / 54;
            const p = at(r);
            const angle = r * 7.6 + sequence * 1.77;
            const fold = Math.sin(angle) * z + Math.cos(angle * 0.75) * (z * z - 0.5) * 0.72;
            const envelope = Math.sin(r * Math.PI) * extent;
            base.lineTo(p.x + envelope * z * 0.24, p.y + envelope * fold);
          }
          base.stroke();
        }
      }
    };
    let frame = 0,
      previous = 0,
      visible = false;
    const draw = (now: number) => {
      cancelAnimationFrame(frame);
      const reduced = media.matches || root.hasAttribute("data-reduced-motion");
      const animate = moving && visible && !paused && !reduced && !document.hidden;
      if (animate && previous) timeline.elapsed += Math.min(90, now - previous);
      previous = animate ? now : 0;
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.globalAlpha = 1;
      ctx.clearRect(0, 0, w, h);
      ctx.drawImage(backing, 0, 0);
      if (!moving) return;
      const texture = brush(dark);
      let running = false;
      for (const { at, started, strong, length, delay, b } of tracks) {
        if (!strong) continue;
        const time = (reduced ? 800 : timeline.elapsed - started) - delay;
        if (time < 1300) running = true;
        if (time <= 0 || time >= 1300) continue;
        const t = Math.min(1, time / 1130);
        const u = t * t * (3 - 2 * t);
        const head = at(u);
        if (head.x < -160 || head.x > width + 160 || head.y < -160 || head.y > height + 160)
          continue;
        const span = Math.min(length * 0.34, 48 + 86 * airy, length * u);
        if (span <= 0) continue;
        const tail = at(Math.max(0, u - (span / Math.max(1, length)) * 0.54));
        const angle = Math.atan2(head.y - tail.y, head.x - tail.x);
        const cos = Math.cos(angle) * density,
          sin = Math.sin(angle) * density;
        const fade = Math.min(1, time / 195, (1300 - time) / 290);
        const alpha = focus !== undefined ? 1 : Math.min(1, 0.36 + airy * 0.87);
        ctx.globalAlpha = fade * alpha;
        ctx.setTransform(cos, sin, -sin, cos, head.x * density, head.y * density);
        const size = Math.min(span * 0.42, 15 + airy * 19);
        ctx.drawImage(texture, -span, -size / 2, span * 1.108, size);
        if (t === 1) {
          ctx.setTransform(density, 0, 0, density, 0, 0);
          ctx.globalAlpha = fade * 0.65 * airy;
          ctx.beginPath();
          ctx.arc(b.x, b.y, 10 + (time - 1130) * 0.052, 0, Math.PI * 2);
          ctx.strokeStyle = dark ? "#98eaff" : "#548df4";
          ctx.lineWidth = 1.2;
          ctx.stroke();
        }
      }
      if (running && animate) frame = requestAnimationFrame(draw);
    };
    const refresh = () => {
      previous = 0;
      draw(performance.now());
    };
    backdrop();
    const observer = new IntersectionObserver(([entry]) => {
      visible = !!entry?.isIntersecting;
      refresh();
    });
    observer.observe(el);
    const appearance = new MutationObserver(() => {
      backdrop();
      refresh();
    });
    appearance.observe(root, {
      attributes: true,
      attributeFilter: ["data-theme", "data-reduced-motion"],
    });
    media.addEventListener("change", refresh);
    document.addEventListener("visibilitychange", refresh);
    refresh();
    return () => {
      cancelAnimationFrame(frame);
      appearance.disconnect();
      observer.disconnect();
      media.removeEventListener("change", refresh);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [width, height, points, routes, moving, paused, focus]);
  return (
    <canvas
      aria-label={tr("成员间的收发路径")}
      ref={canvas}
      data-paths={routes.length}
      data-moving={moving}
    />
  );
}

// 工具进度与状态文案频繁更新，但只要收发、视口和焦点没变，就复用当前画面。
export const SignalField = memo(
  Field,
  (a, b) =>
    a.points === b.points &&
    a.width === b.width &&
    a.height === b.height &&
    a.moving === b.moving &&
    a.paused === b.paused &&
    a.focus === b.focus &&
    a.routes.length === b.routes.length &&
    a.routes.every((r, i) => {
      const next = b.routes[i];
      return (
        next !== undefined &&
        r.from === next.from &&
        r.to === next.to &&
        r.count === next.count &&
        r.event.sequence === next.event.sequence
      );
    }),
);
