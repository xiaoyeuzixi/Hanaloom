import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { RefreshCw } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { AccountQuota, Provider } from "../../generated/contracts";
import { errorMessage } from "../../state/useApplication";
import { QuotaDetails, quotaTime } from "./QuotaDetails";

type Reading = {
  quota?: AccountQuota;
  error?: string;
  busy?: boolean;
  failedAt?: number;
  connection?: string;
};

export function balanceText(reading?: Reading, withLabel = false) {
  if (!reading) return "待查询";
  const q = reading.quota;
  if (!q) return reading.error ? "查询失败" : "查询中…";
  const amount = q.amounts[0];
  const failed = !!reading.error || q.queryFailed;
  const stale = q.state === "unknown" || !!reading.error;
  if (
    amount &&
    (q.state === "available" || q.state === "exhausted" || (stale && q.observedAt != null))
  ) {
    const n = Number(amount.remaining);
    const value =
      Number.isFinite(n) && Math.abs(n) >= 0.01
        ? n.toLocaleString(undefined, { maximumFractionDigits: 2 })
        : amount.remaining;
    if (stale)
      return `上次余额 ${value} ${amount.unit} · ${quotaTime(q.observedAt ?? q.checkedAt)} · ${failed ? "刷新失败" : "待确认"}`;
    return `${withLabel ? `${amount.label} ` : ""}${value} ${amount.unit}`.trim();
  }
  if (q.state === "unsupported") return "未提供余额";
  if (q.state === "signedOut") return "凭据无效";
  if (q.state === "exhausted") return "余额不足";
  return failed ? "查询失败" : stale ? "余额待确认" : "可用";
}

export function useServiceBalances(providers: Provider[], visible: boolean) {
  const [values, setValues] = useState<Record<string, Reading>>({});
  const sequence = useRef(new Map<string, number>());
  // 只随连接或页面变化读取。查询同一连接时由 Rust 合并并发请求并复用近期读数。
  const configurations = JSON.stringify(
    providers.map((p) => [p.id, p.baseUrl, p.credential, p.authKind, p.protocol]),
  );
  const connections = useRef(new Map<string, string>());
  const refresh = useCallback(async (id: string, force: boolean) => {
    const serial = (sequence.current.get(id) ?? 0) + 1;
    const connection = connections.current.get(id);
    if (!connection) return;
    sequence.current.set(id, serial);
    const current = () =>
      sequence.current.get(id) === serial && connection === connections.current.get(id);
    setValues((previous) => ({
      ...previous,
      [id]: {
        ...(previous[id]?.connection === connection ? previous[id] : {}),
        connection,
        busy: true,
      },
    }));
    try {
      const quota = await invoke<AccountQuota>("provider_balance", { id, force });
      if (current()) setValues((previous) => ({ ...previous, [id]: { quota, connection } }));
    } catch (e) {
      if (current())
        setValues((previous) => ({
          ...previous,
          [id]: {
            ...previous[id],
            busy: false,
            failedAt: Math.floor(Date.now() / 1000),
            error: errorMessage(e),
          },
        }));
    }
  }, []);
  useEffect(() => {
    if (!visible) return;
    let active = true;
    connections.current = new Map(
      (JSON.parse(configurations) as [string, ...unknown[]][]).map((row) => [
        row[0],
        JSON.stringify(row),
      ]),
    );
    const selected = connections.current;
    const ids = [...selected.keys()];
    for (const id of sequence.current.keys()) if (!selected.has(id)) sequence.current.delete(id);
    setValues((previous) => {
      const entries = Object.entries(previous).filter(
        ([id, reading]) => selected.has(id) && reading.connection === selected.get(id),
      );
      return entries.length === Object.keys(previous).length
        ? previous
        : Object.fromEntries(entries);
    });
    const subscription = listen<string>("provider-balance-changed", ({ payload: id }) => {
      const connection = connections.current.get(id);
      if (!active || !connection) return;
      void invoke<AccountQuota | null>("cached_provider_balance", { id })
        .then((quota) => {
          if (!active || !quota || connection !== connections.current.get(id)) return;
          setValues((previous) =>
            (previous[id]?.quota?.checkedAt ?? 0) > quota.checkedAt
              ? previous
              : { ...previous, [id]: { quota, connection } },
          );
        })
        .catch(() => undefined);
    });
    const read = async () => {
      for (let i = 0; active && i < ids.length; i += 3)
        await Promise.all(ids.slice(i, i + 3).map((id) => refresh(id, false)));
    };
    void subscription.then(read, read);
    return () => {
      active = false;
      void subscription.then((off) => off()).catch(() => undefined);
    };
  }, [configurations, visible, refresh]);
  return { values, refresh };
}

export function ServiceBalance({
  reading,
  onRefresh,
}: {
  reading?: Reading;
  onRefresh: () => void;
}) {
  const [details, showDetails] = useState(false);
  const quota = reading?.quota;
  return (
    <section className="service-balance" aria-label="服务余额">
      <div className="service-balance-line">
        <span>服务余额</span>
        <strong
          aria-live="polite"
          title={quota ? `最近检查 ${quotaTime(quota.checkedAt)}` : undefined}
        >
          {balanceText(reading)}
        </strong>
        {quota && (
          <button
            type="button"
            className="text-button"
            aria-expanded={details}
            onClick={() => showDetails(!details)}
          >
            {details ? "收起" : "明细"}
          </button>
        )}
        <button
          type="button"
          className="icon-button"
          aria-label="刷新余额"
          title="刷新余额"
          disabled={reading?.busy}
          aria-busy={!!reading?.busy}
          onClick={onRefresh}
        >
          <RefreshCw size={15} aria-hidden="true" />
        </button>
      </div>
      {details && quota && <QuotaDetails quota={quota} />}
      {reading?.error && (
        <p role="status">
          {reading.error}
          {reading.failedAt && ` · 本次检查 ${quotaTime(reading.failedAt)}`}
        </p>
      )}
    </section>
  );
}
