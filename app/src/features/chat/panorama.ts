import type { AgentSignal } from "../../generated/contracts";
import type { AgentNetwork } from "./agentMap";

export type Point = { x: number; y: number };
export type Camera = Point & { scale: number };
export const fit: Camera = { x: 0, y: 0, scale: 1 };
const clamp = (n: number, limit: number) => Math.min(limit, Math.max(-limit, n));

/** 位移以视口为单位，切换全屏或调整侧栏时保留缩放中心。 */
export function pan(view: Camera, x: number, y: number): Camera {
  const limit = Math.max(0, view.scale * 0.5 - 0.16);
  return { scale: view.scale, x: clamp(view.x + x, limit), y: clamp(view.y + y, limit) };
}

export function zoom(view: Camera, factor: number, x = 0, y = 0) {
  const scale = Math.max(0.5, Math.min(8, view.scale * factor));
  const d = 1 - scale / view.scale;
  return pan({ ...view, scale }, (x - view.x) * d, (y - view.y) * d);
}

/** 两侧交错排座，中间保留信号穿行的空间。消息、等待与交付都不改变座位。 */
export function panoramaLayout(count: number, width: number, height: number) {
  if (!count || width <= 0 || height <= 0) return { points: [], step: 0, dx: 0, dy: 0 };
  const half = Math.ceil(count / 2);
  const bank = width * 0.385;
  const available = height * 0.95;
  const cols = Math.max(
    1,
    Math.min(half, Math.round(Math.sqrt((half * bank) / (available * 1.12)))),
  );
  const rows = Math.max(1, Math.ceil(half / cols));
  const dx = bank / cols;
  const dy = available / (rows + 0.26);
  const step = Math.min(dx, dy);
  const points = Array.from({ length: count }, (_, i) => {
    const side = i % 2;
    const rank = Math.floor(i / 2);
    const row = Math.floor(rank / cols);
    const col = rank % cols;
    const seats = Math.min(cols, Math.floor((count + 1 - side) / 2) - row * cols);
    const offset = (cols - seats) / 2;
    const y = height / 2 + (row - (rows - 1) / 2 + (col % 2 ? 0.13 : -0.13)) * dy;
    const bow = Math.sin((y / height) * Math.PI) * Math.min(dx * 0.45, width * 0.024);
    const inner = width * 0.032 + (offset + col + 0.5) * dx + bow;
    return { x: side ? width - inner : inner, y };
  });
  return { points, step, dx, dy };
}

export function project(p: Point, view: Camera, width: number, height: number): Point {
  return {
    x: (p.x - width / 2) * view.scale + (0.5 + view.x) * width,
    y: (p.y - height / 2) * view.scale + (0.5 + view.y) * height,
  };
}

/** 每一组从首条真实时间戳起算，跨越空闲期直接跳到下一条，不补造中间动作。 */
export function batchEnd(events: readonly AgentSignal[], start: number) {
  const first = events[start];
  if (!first) return start;
  const until = Date.parse(first.at) + 3000;
  let end = start;
  while (end + 1 < events.length && Date.parse(events[end + 1]?.at ?? "") < until) end++;
  return end;
}

export function recentBatch(events: readonly AgentSignal[], end = events.length - 1) {
  const last = events[end];
  if (!last) return [];
  const after = Date.parse(last.at) - 3000;
  let start = end;
  while (start > 0 && Date.parse(events[start - 1]?.at ?? "") > after) start--;
  return events.slice(start, end + 1);
}

export type Route = {
  from: number;
  to: number;
  count: number;
  event: AgentSignal;
};

/** 同向同类回执共用一束，双向分开。每次回执仍可在侧栏和时间轴中单独定位。 */
export function routesFor(network: AgentNetwork, events: readonly AgentSignal[]) {
  const index = new Map(network.members.map((a, i) => [a.id, i]));
  const routes = new Map<string, Route>();
  for (const event of events) {
    const from = index.get(network.forRun(event.sourceRun)?.id ?? "");
    const to = index.get(network.forRun(event.targetRun)?.id ?? "");
    if (from === undefined || to === undefined || from === to) continue;
    const key = `${from}/${to}/${event.kind}`;
    const prev = routes.get(key);
    routes.set(key, { from, to, event, count: (prev?.count ?? 0) + 1 });
  }
  return [...routes.values()];
}
