import type { Element, ElementContent, Root } from "hast";
import { memo, useContext, useState } from "react";
import Markdown, { defaultUrlTransform } from "react-markdown";
import remarkGfm from "remark-gfm";
import { useLocale } from "../appearance";
import { fileMenuEvents, WorkspaceLinks } from "../features/workspace/fileMenu";
import { localLinkPath } from "../features/workspace/localPath";
import type { WebSource } from "../generated/contracts";
import { tr } from "../i18n.ts";
import { WebPageReader } from "./WebPageReader";

// 只转换正文中的引用，代码和现有链接保留 Markdown 自己的语义。
function citations() {
  return (root: Root) => {
    function walk(parent: Root | Element) {
      for (let i = 0; i < parent.children.length; i++) {
        const item = parent.children[i];
        if (!item) continue;
        if (item.type === "element" && !["a", "code", "pre"].includes(item.tagName)) walk(item);
        if (item.type !== "text") continue;
        const nodes: ElementContent[] = [];
        let end = 0;
        for (const m of item.value.matchAll(
          /\[(?:#([1-9]\d{0,9})|(W[a-f0-9]{12}-[1-5](?::P[1-9]\d{0,2})?))\]/g,
        )) {
          nodes.push(
            { type: "text", value: item.value.slice(end, m.index) },
            {
              type: "element",
              tagName: "a",
              properties: { href: m[2] ? `#web-${m[2]}` : `#message-${m[1]}` },
              children: [{ type: "text", value: m[0] }],
            },
          );
          end = m.index + m[0].length;
        }
        if (end) {
          nodes.push({ type: "text", value: item.value.slice(end) });
          parent.children.splice(i, 1, ...nodes);
          i += nodes.length - 1;
        }
      }
    }
    walk(root);
  };
}

export const MarkdownBody = memo(function MarkdownBody({
  text,
  onCitation,
  sources,
  runId,
  paragraphRefs,
  fileBase,
  fileRoot = "project",
}: {
  text: string;
  onCitation?: (n: number) => void;
  sources?: WebSource[];
  runId?: string;
  paragraphRefs?: string[];
  fileBase?: string;
  fileRoot?: string;
}) {
  useLocale();
  const links = useContext(WorkspaceLinks);
  const [reading, setReading] = useState<{ source: WebSource; paragraph: number } | null>(null);
  return (
    <div className="markdown-body">
      <Markdown
        skipHtml
        urlTransform={(url, key) =>
          key === "href" && links && localLinkPath(url, links.projectPath, fileBase)
            ? url
            : defaultUrlTransform(url)
        }
        remarkPlugins={[remarkGfm]}
        rehypePlugins={onCitation || sources?.length ? [citations] : []}
        components={{
          a: ({ href, children }) => {
            if (href?.startsWith("#web-")) {
              const reference = href.slice(5);
              const [id, number] = reference.split(":P");
              const found = sources?.find((s) => s.id === id);
              if (number) {
                if (!found || !runId || !paragraphRefs?.includes(reference)) return children;
                return (
                  <button
                    type="button"
                    className="web-citation"
                    title={found.title}
                    onClick={() => setReading({ source: found, paragraph: Number(number) })}
                  >
                    {new URL(found.url).hostname} {tr("· 第")} {number} {tr("段")}
                  </button>
                );
              }
              return found ? (
                <a
                  className="web-citation"
                  href={found.url}
                  target="_blank"
                  rel="noreferrer"
                  title={found.title}
                  aria-label={tr("打开来源：{0}", found.title)}
                >
                  {new URL(found.url).hostname}
                </a>
              ) : (
                children
              );
            }
            const match = href?.match(/^#message-(\d+)$/);
            if (match && onCitation)
              return (
                <button
                  type="button"
                  className="discussion-citation"
                  onClick={() => onCitation(Number(match[1]))}
                >
                  {children}
                </button>
              );
            const file = href && links && localLinkPath(href, links.projectPath, fileBase);
            if (file && links)
              return (
                <button
                  type="button"
                  className="markdown-file"
                  title={file}
                  onClick={() => links.open(fileRoot, file)}
                  {...fileMenuEvents(file, links.menu, fileRoot)}
                >
                  {children}
                </button>
              );
            return href && /^https?:\/\//i.test(href) ? (
              <a href={href} target="_blank" rel="noreferrer">
                {children}
              </a>
            ) : (
              children
            );
          },
          img: ({ alt }) => <span>{alt}</span>,
          table: ({ children }) => (
            <div className="markdown-table">
              <table>{children}</table>
            </div>
          ),
        }}
      >
        {text}
      </Markdown>
      {reading && runId && (
        <WebPageReader
          runId={runId}
          source={reading.source}
          initial={reading.paragraph}
          close={() => setReading(null)}
        />
      )}
    </div>
  );
});
