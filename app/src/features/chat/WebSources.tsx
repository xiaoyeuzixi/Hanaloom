import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { WebPageReader } from "../../components/WebPageReader";
import type { ChatEntry, ChatRun, WebSource } from "../../generated/contracts";
import { currentLocale, tr } from "../../i18n.ts";
import { searchNames } from "../../state/search";
import { errorMessage } from "../../state/useApplication";

export function WebSources({ run, entries }: { run: ChatRun; entries: ChatEntry[] }) {
  const [saving, setSaving] = useState(false);
  const [reading, setReading] = useState<WebSource | null>(null);
  const [saved, setSaved] = useState("");
  const [error, setError] = useState("");
  const evidence = run.research;
  const sources = new Map<string, WebSource>(evidence?.sources.map((s) => [s.id, s]));
  for (const entry of entries) {
    for (const source of entry.citations ?? []) sources.set(source.id, source);
  }
  if (!evidence && !sources.size) return null;

  async function save() {
    setSaving(true);
    setSaved("");
    setError("");
    try {
      const name = await invoke<string | null>("save_web_sources", { runId: run.id });
      if (name) setSaved(name);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <details className="web-sources">
      <summary>
        {evidence ? tr("网页来源 · {0}", sources.size) : tr("引用来源 · {0}", sources.size)}
        {evidence?.queries.length ? <span>{evidence.queries.join(" · ")}</span> : null}
      </summary>
      {evidence ? (
        <small>
          {searchNames[evidence.provider]} ·{" "}
          {new Date(evidence.fetchedAt * 1000).toLocaleString(currentLocale())}{" "}
          {evidence.partial && tr(" · 部分引擎未响应")}
        </small>
      ) : null}
      {sources.size > 0 && (
        <>
          <ol>
            {Array.from(sources.values()).map((s) => (
              <li key={s.id}>
                <a href={s.url} target="_blank" rel="noreferrer">
                  {s.title}
                </a>
                <small>
                  {s.id} · {new URL(s.url).hostname}
                </small>
                {s.snippet && <p>{s.snippet}</p>}
                <button
                  type="button"
                  className="text-button read-page"
                  onClick={() => setReading(s)}
                >
                  {tr("阅读正文")}
                </button>
              </li>
            ))}
          </ol>
          <div className="web-source-export">
            <button
              type="button"
              className="text-button"
              disabled={saving}
              onClick={() => void save()}
            >
              {tr("导出来源 Markdown")}
            </button>
            {saved && (
              <small role="status">
                {tr("已保存 ·")} {saved}
              </small>
            )}
            {error && <small role="alert">{error}</small>}
          </div>
        </>
      )}
      {reading && <WebPageReader runId={run.id} source={reading} close={() => setReading(null)} />}
    </details>
  );
}
