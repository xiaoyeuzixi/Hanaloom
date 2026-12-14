import { invoke } from "@tauri-apps/api/core";
import { createContext, useContext, useEffect, useRef, useState } from "react";
import type { WebPage, WebSource } from "../generated/contracts";
import { currentLocale, tr } from "../i18n.ts";
import { errorMessage } from "../state/useApplication";
import { Modal } from "./Modal";
import "./web-page-reader.css";

export const QuoteParagraph = createContext<((tag: string) => void) | null>(null);

export function appendQuote(draft: string, tag: string) {
  const space = draft && !/\s$/.test(draft) ? " " : "";
  return `${draft}${space}${tag} `;
}

export function WebPageReader({
  runId,
  source,
  initial,
  close,
}: {
  runId: string;
  source: WebSource;
  initial?: number;
  close: () => void;
}) {
  const quote = useContext(QuoteParagraph);
  const [page, setPage] = useState<WebPage | null>(null);
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  const [selected, select] = useState(initial ?? 0);
  const article = useRef<HTMLDivElement>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: 手动重试需要重新启动本次读取并清理上一次回调。
  useEffect(() => {
    let active = true;
    setError("");
    void invoke<WebPage>("read_web_page", { runId, sourceId: source.id })
      .then((value) => {
        if (active) setPage(value);
      })
      .catch((e) => {
        if (active) setError(errorMessage(e));
      });
    return () => {
      active = false;
    };
  }, [runId, source.id, attempt]);
  useEffect(() => {
    if (page && initial)
      article.current
        ?.querySelector(`[data-number="${initial}"]`)
        ?.scrollIntoView({ block: "center" });
  }, [page, initial]);
  return (
    <Modal title={source.title} className="web-reader" onClose={close}>
      <div className="web-reader-meta">
        <a href={page?.finalUrl ?? source.url} target="_blank" rel="noreferrer">
          {new URL(page?.finalUrl ?? source.url).hostname}
        </a>
        {page && (
          <span>
            {new Date(page.fetchedAt * 1000).toLocaleString(currentLocale())} ·{" "}
            {page.paragraphs.length} {tr("段")}
            {page.truncated && tr(" · 已截断")}
          </span>
        )}
      </div>
      <div className="web-reader-body" ref={article}>
        {error ? (
          <div role="alert">
            {error}{" "}
            <button type="button" className="text-button" onClick={() => retry(attempt + 1)}>
              {tr("重试")}
            </button>
          </div>
        ) : (
          !page && <p role="status">{tr("正在读取正文…")}</p>
        )}
        {page?.paragraphs.map((text, i) => (
          <label
            // biome-ignore lint/suspicious/noArrayIndexKey: 快照内的段落序号就是持久引用编号。
            key={`${source.id}-${i + 1}`}
            data-number={i + 1}
            className="web-paragraph"
            data-selected={selected === i + 1}
          >
            <input
              type="radio"
              name="web-paragraph"
              checked={selected === i + 1}
              aria-label={tr("第 {0} 段", i + 1)}
              onChange={() => select(i + 1)}
            />
            <span aria-hidden="true">{i + 1}</span>
            <span>{text}</span>
          </label>
        ))}
      </div>
      {quote && page && (
        <footer>
          <button
            type="button"
            className="primary"
            disabled={!selected}
            onClick={() => {
              quote(`[${source.id}:P${selected}]`);
              close();
            }}
          >
            {selected ? tr("引用第 {0} 段", selected) : tr("选择段落以引用")}
          </button>
        </footer>
      )}
    </Modal>
  );
}
