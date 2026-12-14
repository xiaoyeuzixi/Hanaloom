import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { MarkdownBody } from "../../components/MarkdownBody";
import type { Theme } from "../../generated/contracts";
import "./usage-guide.css";
import guide from "./usage-guide.md?raw";

const chapters = guide
  .split(/^## /m)
  .slice(1)
  .map((chapter) => {
    const line = chapter.indexOf("\n");
    return { title: chapter.slice(0, line), content: chapter.slice(line + 1).trim() };
  });

export function UsageGuide() {
  const [error, setError] = useState("");
  const [selected, setSelected] = useState(0);
  const view = useRef<HTMLElement>(null);
  const chapter = chapters[selected];
  useEffect(() => {
    let active = true;
    const show = (theme: Theme) => {
      if (active) document.documentElement.dataset.theme = theme;
    };
    const subscription = listen<Theme>("guide-theme", ({ payload }) => show(payload));
    void invoke<Theme>("guide_appearance").then(show, () => {});
    return () => {
      active = false;
      void subscription.then(
        (unlisten) => unlisten(),
        () => {},
      );
    };
  }, []);
  return (
    <main ref={view} className="usage-guide" aria-labelledby="usage-guide-title">
      <div className="usage-guide-body">
        <header>
          <div>
            <small>{__APP_NAME__}</small>
            <h1 id="usage-guide-title">使用指南</h1>
          </div>
          <button
            type="button"
            className="secondary"
            onClick={() => {
              setError("");
              void invoke("start_guide_tour").catch(() => setError("暂时无法打开界面引导。"));
            }}
          >
            重看界面引导
          </button>
        </header>
        {error && <p role="alert">{error}</p>}
        <div className="usage-guide-layout">
          <nav aria-label="指南目录">
            {chapters.map(({ title }, index) => (
              <button
                key={title}
                type="button"
                aria-current={index === selected ? "page" : undefined}
                onClick={() => {
                  setSelected(index);
                  view.current?.scrollTo({ top: 0 });
                }}
              >
                {title}
              </button>
            ))}
          </nav>
          {chapter && (
            <article aria-labelledby="usage-chapter-title" key={chapter.title}>
              <h2 id="usage-chapter-title">{chapter.title}</h2>
              <MarkdownBody text={chapter.content} />
            </article>
          )}
        </div>
      </div>
    </main>
  );
}
