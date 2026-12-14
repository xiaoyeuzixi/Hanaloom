import { useId, useState } from "react";
import type { RunUsagePoint, UsageOverview, UsageTotals } from "../../generated/contracts";
import { numberFormat, tr } from "../../i18n.ts";

const numbers = numberFormat();
export const percent = numberFormat({
  style: "percent",
  maximumFractionDigits: 1,
});
const compact = numberFormat({ notation: "compact", maximumFractionDigits: 1 });
export const tokens = (value: number | null) =>
  value === null ? tr("未上报") : numbers.format(value);
export const cacheRate = ({ cached, cacheInput }: UsageTotals) =>
  cached !== null && cacheInput ? cached / cacheInput : null;

type RuntimeName = (runtime: string) => string;

function RecentRuns({ runs, runtimeName }: { runs: RunUsagePoint[]; runtimeName: RuntimeName }) {
  const [selection, select] = useState<number | null>(null);
  const gradient = useId();
  const selected = runs.findIndex((run) => run.sequence === selection);
  const index = selected < 0 ? runs.length - 1 : selected;
  const current = runs[index];
  const peak = Math.max(0, ...runs.map((run) => run.total ?? 0));
  const points = runs.map((run, i) => ({
    x: runs.length === 1 ? 50 : (i * 100) / (runs.length - 1),
    y: run.total === null ? null : 94 - (run.total / (peak || 1)) * 86,
  }));
  const strokes = [];
  const areas = [];
  for (const [i, point] of points.entries()) {
    if (point.y === null) continue;
    const start = points[i - 1]?.y == null;
    const xy = `${point.x} ${point.y}`;
    strokes.push(`${start ? "M" : "L"}${xy}`);
    if (start) areas.push(`M${point.x} 94`);
    areas.push(`L${xy}`);
    if (points[i + 1]?.y == null) areas.push(`L${point.x} 94Z`);
  }

  if (!current || !strokes.length) {
    return (
      <p className="usage-trace-empty">
        {current ? tr("最近运行尚未上报总 Token") : tr("完成一次运行后可查看用量走势")}
      </p>
    );
  }

  const detail = `${runtimeName(current.runtime)} · ${tokens(current.total)}${current.total === null ? "" : " Token"}`;
  const point = points[index];
  const choose = (i: number) => select(runs[i]?.sequence ?? null);
  return (
    <figure className="usage-trace">
      <figcaption>
        <span>
          {tr("最近")} {runs.length} {tr("次运行")}
        </span>
        <span className="usage-point-detail">{detail}</span>
      </figcaption>
      <div className="usage-plot">
        <span className="usage-plot-scale" aria-hidden="true">
          {compact.format(peak)}
        </span>
        <div className="usage-plot-body">
          <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
            <defs>
              <linearGradient
                id={gradient}
                x1="0"
                y1="0"
                x2="0"
                y2="1"
                gradientUnits="objectBoundingBox"
              >
                <stop stopColor="var(--trend-color)" stopOpacity=".22" />
                <stop offset="1" stopColor="var(--trend-color)" stopOpacity="0" />
              </linearGradient>
            </defs>
            <path d={areas.join(" ")} fill={`url(#${gradient})`} />
            <path
              d={strokes.join(" ")}
              fill="none"
              stroke="var(--trend-color)"
              strokeWidth="2"
              strokeLinejoin="round"
              strokeLinecap="round"
              vectorEffect="non-scaling-stroke"
            />
          </svg>
          {points.map(
            (p, i) =>
              p.y !== null && (
                <i
                  key={runs[i]?.sequence}
                  className="usage-point"
                  style={{ left: `${p.x}%`, top: `${p.y}%` }}
                />
              ),
          )}
          {point && (
            <span className="usage-cursor" style={{ left: `${point.x}%` }} aria-hidden="true">
              {point.y !== null && <i style={{ top: `${point.y}%` }} />}
            </span>
          )}
          {runs.length > 1 && (
            <input
              type="range"
              min={0}
              max={runs.length - 1}
              value={index}
              aria-label={tr("查看单次运行用量")}
              aria-valuetext={tr("最近 {0} 次中的第 {1} 次，{2}", runs.length, index + 1, detail)}
              onChange={(event) => choose(event.currentTarget.valueAsNumber)}
              onPointerMove={(event) => {
                if (event.pointerType !== "mouse" || event.buttons) return;
                const rect = event.currentTarget.getBoundingClientRect();
                choose(
                  Math.round(
                    Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width)) *
                      (runs.length - 1),
                  ),
                );
              }}
              onPointerLeave={(event) => {
                if (event.currentTarget !== document.activeElement) select(null);
              }}
              onBlur={() => select(null)}
            />
          )}
        </div>
        <span className="usage-plot-zero" aria-hidden="true">
          0
        </span>
      </div>
      <div className="usage-plot-labels" aria-hidden="true">
        <span>{tr("较早")}</span>
        <span>{tr("最近")}</span>
      </div>
    </figure>
  );
}

function CacheGauge({ counts }: { counts: UsageTotals }) {
  const ratio = cacheRate(counts);
  const arc = "M 12 84 A 74 74 0 0 1 160 84";
  return (
    <section className="usage-cache" aria-labelledby="usage-cache-title">
      <h2 id="usage-cache-title">{tr("输入缓存命中率")}</h2>
      <div className="usage-gauge">
        <svg viewBox="0 0 172 92" aria-hidden="true">
          <path d={arc} className="usage-gauge-track" />
          {ratio !== null && ratio > 0 && (
            <path
              d={arc}
              className="usage-gauge-hit"
              pathLength="100"
              strokeDasharray={`${Math.min(100, ratio * 100)} 100`}
            />
          )}
        </svg>
        <strong className="usage-rate">
          {ratio === null ? tr("暂无数据") : percent.format(ratio)}
        </strong>
      </div>
      <dl className="usage-cache-facts">
        <div>
          <dt>{tr("命中 Token")}</dt>
          <dd>{tokens(counts.cached)}</dd>
        </div>
        <div>
          <dt>{tr("可比输入")}</dt>
          <dd>{tokens(counts.cacheInput)}</dd>
        </div>
      </dl>
    </section>
  );
}

export function UsageSummary({
  data,
  runtimeName,
}: {
  data: UsageOverview;
  runtimeName: RuntimeName;
}) {
  const { counts } = data;
  return (
    <>
      <header className="usage-heading">
        <h1>{tr("Token 用量")}</h1>
        <span>
          {tokens(counts.reportedRuns)} / {tokens(counts.runs)} {tr("次运行已上报")}
        </span>
      </header>
      <div className="usage-highlights">
        <div className="usage-hero">
          <div className="usage-hero-head">
            <div>
              <h2>{tr("累计 Token")}</h2>
              <strong className="usage-total">{tokens(counts.total)}</strong>
            </div>
            <dl className="usage-io">
              <div>
                <dt>{tr("输入")}</dt>
                <dd>{tokens(counts.input)}</dd>
              </div>
              <div>
                <dt>{tr("输出")}</dt>
                <dd>{tokens(counts.output)}</dd>
              </div>
            </dl>
          </div>
          <RecentRuns runs={data.recentRuns} runtimeName={runtimeName} />
        </div>
        <CacheGauge counts={counts} />
      </div>
    </>
  );
}
