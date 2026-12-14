import { invoke } from "@tauri-apps/api/core";
import { ChevronRight } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { HistoryCursor, HistoryResults } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { errorMessage } from "../../state/useApplication";
import type { HistoryItem } from "./sessionHistory";

export function HistoryMatches({
  query,
  archived,
  items,
  hasNames,
  onOpen,
}: {
  query: string;
  archived: boolean;
  items: Map<string, HistoryItem>;
  hasNames: boolean;
  onOpen: (id: string, sequence: number | null) => void;
}) {
  // 快照刷新时同一组会话沿用正在读取的结果。
  const scope = JSON.stringify([...items.keys()].sort());
  const { runtimeName } = useIntegrations();
  const [results, setResults] = useState<HistoryResults | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const version = useRef(0);
  const pending = useRef(false);
  const read = useCallback(
    async (cursor: HistoryCursor | null) => {
      if (pending.current) return;
      const request = version.current;
      pending.current = true;
      setBusy(true);
      setError("");
      try {
        const page = await invoke<HistoryResults>("history_search", {
          input: { query, cursor },
          archived,
          sessions: JSON.parse(scope),
        });
        if (request === version.current)
          setResults((old) =>
            cursor && old ? { ...page, hits: [...old.hits, ...page.hits] } : page,
          );
      } catch (e) {
        if (request === version.current) setError(errorMessage(e));
      } finally {
        if (request === version.current) {
          setBusy(false);
          pending.current = false;
        }
      }
    },
    [query, archived, scope],
  );
  useEffect(() => {
    setResults(null);
    setError("");
    const timer = window.setTimeout(() => void read(null), 200);
    return () => {
      version.current++;
      pending.current = false;
      window.clearTimeout(timer);
    };
  }, [read]);
  if (!error && !results)
    return busy && !hasNames ? (
      <p className="field-hint" role="status">
        {tr("正在搜索聊天正文…")}
      </p>
    ) : null;
  if (!error && !results?.hits.length)
    return hasNames ? null : (
      <p className="empty-state" role="status">
        {tr("没有符合条件的会话或消息")}
      </p>
    );
  return (
    <section className="session-library-group history-matches" aria-label={tr("聊天正文")}>
      <h2>{tr("聊天正文")}</h2>
      <div className="library-list">
        {results?.hits.map((hit) => {
          const item = items.get(hit.sessionId);
          if (!item) return null;
          return (
            <button
              type="button"
              className="history-hit"
              key={`${hit.sessionId}/${hit.sequence}`}
              onClick={() => onOpen(hit.sessionId, hit.sequence)}
            >
              <span className="history-hit-main">
                <span className="history-hit-source">
                  {item.kind} · {item.title}
                </span>
                <span className="history-excerpt">
                  <strong>
                    {hit.speaker === "助手" && hit.runtime
                      ? runtimeName(hit.runtime)
                      : hit.speaker === "助手" || hit.speaker === "用户" || hit.speaker === "系统"
                        ? tr(hit.speaker)
                        : hit.speaker}
                  </strong>
                  {hit.leading}
                  <mark>{hit.matched}</mark>
                  {hit.trailing}
                </span>
              </span>
              <ChevronRight size={15} aria-hidden="true" />
            </button>
          );
        })}
      </div>
      {error && <p role="alert">{error}</p>}
      {(results?.nextCursor || error) && (
        <button
          type="button"
          className="text-button"
          disabled={busy}
          onClick={() => void read(results?.nextCursor ?? null)}
        >
          {busy ? tr("正在读取…") : error ? tr("重试搜索") : tr("更多匹配消息")}
        </button>
      )}
    </section>
  );
}
