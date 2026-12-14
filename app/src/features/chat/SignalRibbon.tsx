import { useLayoutEffect, useRef } from "react";
import type { AgentSignal } from "../../generated/contracts";

type Props = {
  sequence: number;
  moving: boolean;
  reverse: boolean;
  paused: boolean;
  kind: AgentSignal["kind"];
};
type Brush = CanvasRenderingContext2D;
const tau = 2 * Math.PI;
const { cos, sin, exp, abs, min, max } = Math;
const smooth = (x: number) => x * x * (3 - 2 * x);
const bell = (x: number) => exp(-x * x);

/** 把一张折叠的薄曲面投影成密集纤维。截面转向时自然收拢，展宽处可看到背面的纹理。 */
function paint(
  c: Brush,
  w: number,
  h: number,
  dark: boolean,
  t: number,
  age: number,
  reverse: boolean,
  kind: Props["kind"],
  pointer: { x: number; y: number },
) {
  c.clearRect(0, 0, w, h);
  const progress = smooth(min(1, max(0, (age - 60) / 1400)));
  const packet = age < 1850 ? sin(Math.PI * min(1, age / 1850)) : 0;
  const head = reverse ? 1 - progress : progress;
  const height = min(0.39 * h, w * 0.225);
  const time = t * 0.00072;
  const twist = 0.44 * sin(time * 0.84) + (kind === "result" ? 0.6 : kind === "start" ? -0.5 : 0);
  const cols = max(54, min(140, Math.ceil(w / 4)));
  const sections: {
    x: number;
    y: number;
    r: number;
    a: number;
    b: number;
    v: number;
    s: number;
  }[] = [];
  for (let i = 0; i <= cols; i++) {
    const u = i / cols;
    const envelope = sin(u * Math.PI) ** 0.84;
    const phase = tau * u;
    const pulse = packet * bell((u - head) * 5.8);
    const tilt = pointer.y * bell((u - pointer.x) * 5);
    const wave = cos(phase * 1.31 + 0.28 + twist) * 0.36 + 0.11 * sin(phase * 2.4 - time);
    const stem =
      height * envelope * (wave + tilt * 0.42 + pulse * sin(phase * 2.3 - age * 0.006) * 0.19);
    const r = height * envelope * (0.76 + pulse * 0.33 + cos(time + phase) * 0.055);
    const a = phase * 1.34 + 0.25 + 0.48 * sin(time * 0.76) + tilt;
    sections.push({
      x: u * w,
      y: h * 0.5 + stem,
      r,
      a: sin(a),
      b: cos(a),
      v: cos(phase * 0.91 - 0.23 + twist),
      s: sin(phase * 1.6 + time * 0.65),
    });
  }
  const gradient = (colors: string[]) => {
    const g = c.createLinearGradient(0, 0, w, 0);
    for (const [i, color] of colors.entries()) g.addColorStop(i / (colors.length - 1), color);
    return g;
  };
  const front = gradient(
    dark
      ? ["#5d97ff", "#38ceff", "#95efff", "#547eff", "#6dbaff"]
      : ["#3478ff", "#0963ec", "#0ab7ee", "#4240d8", "#317aff"],
  );
  const back = gradient(
    dark
      ? ["#50d5ff", "#4362ff", "#5080ff", "#7eefff", "#118fff"]
      : ["#00a4f5", "#527bfb", "#3835c4", "#00b0eb", "#317bff"],
  );
  c.lineCap = "round";
  c.lineJoin = "round";
  const lines = w < 320 ? 50 : 82;
  for (let layer = 0; layer < 2; layer++) {
    c.strokeStyle = layer ? front : back;
    for (let j = 0; j <= lines; j++) {
      const z = (j * 2) / lines - 1;
      const edge = abs(z) ** 8;
      const chord = sin(Math.PI * z);
      c.beginPath();
      for (const p of sections) {
        const fold = layer
          ? p.a * z * 0.88 + p.b * (z * z - 0.4) * 0.68 + chord * 0.12
          : p.v * z * 0.66 - p.s * 0.42 + (z * z - 0.5) * 0.36;
        c.lineTo(p.x + p.r * p.b * z * 0.18, p.y + p.r * fold);
      }
      c.globalAlpha = (layer ? 0.27 : 0.135) + 0.22 * edge;
      c.lineWidth = j === 0 || j === lines ? 1.1 : 0.65 + 0.2 * edge;
      c.stroke();
    }
  }
  // 细碎光屑平时在原处起伏。只有新回执或回放才出现单向穿越的波峰。
  const yAt = (u: number, z: number) => {
    const p = sections[Math.round(u * cols)];
    return p
      ? p.y + p.r * (p.a * z * 0.88 + p.b * (z * z - 0.4) * 0.68 + sin(Math.PI * z) * 0.12)
      : h / 2;
  };
  c.fillStyle = dark ? "#91daff" : "#2869e9";
  for (let i = 1; i < min(500, w); i++) {
    const u = (i * 0.61803398875) % 1;
    const z = sin(i * 42.37);
    const r = (0.48 + 0.44 * cos(i * 3.32)) * (dark ? 1.25 : 1);
    const y =
      yAt(u, z) + sin(i * 82.96 + time * 0.43) * (0.1 + (i % 7) * 0.06) * height * sin(Math.PI * u);
    c.globalAlpha = 0.18 + 0.36 * (0.5 + 0.5 * sin(i * 52.13 + time));
    c.fillRect(w * u, y, r * 1.8, r * 1.8);
  }
  if (packet <= 0) return;
  c.strokeStyle = dark ? "#ebfdff" : "#024ff0";
  for (let i = 0; i < 80; i++) {
    const offset = (i * 0.618034) % 1;
    const u = head + (reverse ? 1 : -1) * (0.42 * offset ** 2 - 0.032);
    if (u <= 0 || u >= 1) continue;
    const z = sin(i * 43.76 + time) * (0.22 + offset * 0.84);
    const tail = max(0, min(1, u + (reverse ? 1 : -1) * (0.015 + 0.058 * offset)));
    c.globalAlpha = packet * (1 - offset) ** 1.4;
    c.lineWidth = i % 4 ? 1 : 1.8;
    c.beginPath();
    c.moveTo(tail * w, yAt(tail, z));
    c.lineTo(u * w, yAt(u, z));
    c.stroke();
  }
  const x = w * head,
    y = yAt(head, 0);
  const g = c.createRadialGradient(x, y, 0, x, y, 38);
  g.addColorStop(0, "#ffffff");
  g.addColorStop(0.17, dark ? "#9deaffee" : "#61d1ffb3");
  g.addColorStop(1, "#408dff00");
  c.globalAlpha = packet;
  c.fillStyle = g;
  c.fillRect(x - 38, y - 38, 76, 76);
}

/** 时间只在画面可见时推进。暂停、系统减少动态和已完成会话共用同一静帧。 */
export function SignalRibbon({ sequence, moving, paused, reverse, kind }: Props) {
  const ref = useRef<HTMLCanvasElement>(null);
  const clock = useRef({ time: 0, age: 2000, pulse: -1 });
  useLayoutEffect(() => {
    const el = ref.current;
    const c = el?.getContext("2d");
    if (!el || !c) return;
    const timeline = clock.current;
    if (moving && timeline.pulse !== sequence) {
      timeline.pulse = sequence;
      timeline.age = paused ? 710 : 0;
    } else if (!moving) {
      timeline.age = 2000;
      timeline.pulse = -1;
    }
    const media = matchMedia("(prefers-reduced-motion: reduce)");
    const root = document.documentElement;
    let visible = false,
      previous = 0,
      frame = 0;
    let width = 0,
      height = 0;
    const pointer = { x: 0.5, y: 0 };
    const target = { ...pointer };
    const draw = (now: number) => {
      cancelAnimationFrame(frame);
      const reduce = media.matches || root.hasAttribute("data-reduced-motion");
      const animate = !paused && !reduce && visible && !document.hidden;
      const dt = animate && previous ? min(70, now - previous) : 0;
      previous = animate ? now : 0;
      if (!width || !height) return;
      timeline.time += dt;
      timeline.age += dt;
      const ease = 1 - exp(-dt / 90);
      pointer.x += (target.x - pointer.x) * ease;
      pointer.y += (target.y - pointer.y) * ease;
      paint(
        c,
        width,
        height,
        root.dataset.theme === "dark",
        timeline.time,
        reduce ? 2000 : timeline.age,
        reverse,
        kind,
        pointer,
      );
      if (animate) frame = requestAnimationFrame(draw);
    };
    const refresh = () => draw(performance.now());
    const measure = () => {
      width = el.clientWidth;
      height = el.clientHeight;
      const ratio = min(2, window.devicePixelRatio || 1);
      el.width = Math.round(width * ratio);
      el.height = Math.round(height * ratio);
      c.setTransform(ratio, 0, 0, ratio, 0, 0);
      refresh();
    };
    const move = (e: PointerEvent) => {
      target.x = e.offsetX / max(1, width);
      target.y = (e.offsetY / max(1, height)) * 2 - 1;
    };
    const leave = () => {
      target.y = 0;
    };
    const size = new ResizeObserver(measure);
    const visibility = new IntersectionObserver(([entry]) => {
      visible = !!entry?.isIntersecting;
      refresh();
    });
    const appearance = new MutationObserver(refresh);
    appearance.observe(root, {
      attributes: true,
      attributeFilter: ["data-theme", "data-reduced-motion"],
    });
    size.observe(el);
    visibility.observe(el);
    media.addEventListener("change", refresh);
    document.addEventListener("visibilitychange", refresh);
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerleave", leave);
    measure();
    return () => {
      cancelAnimationFrame(frame);
      appearance.disconnect();
      size.disconnect();
      visibility.disconnect();
      media.removeEventListener("change", refresh);
      document.removeEventListener("visibilitychange", refresh);
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerleave", leave);
    };
  }, [sequence, moving, paused, reverse, kind]);
  return <canvas className="signal-ribbon" data-moving={moving} ref={ref} />;
}
