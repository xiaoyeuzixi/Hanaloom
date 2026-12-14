import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { useAppearance } from "../../appearance";
import { MarkdownBody } from "../../components/MarkdownBody";
import type { Language, Theme } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import "./usage-guide.css";
import english from "./usage-guide.en.md?raw";
import guide from "./usage-guide.md?raw";

type Appearance = [Theme, Language];

const parse = (markdown: string) =>
  markdown
    .split(/^## /m)
    .slice(1)
    .map((chapter) => {
      const line = chapter.indexOf("\n");
      return { title: chapter.slice(0, line), content: chapter.slice(line + 1).trim() };
    });

const guides = { "zh-CN": parse(guide), en: parse(english) };

export function UsageGuide() {
  const [appearance, setAppearance] = useState<Appearance>();
  const locale = useAppearance(appearance?.[0], appearance?.[1]);
  const chapters = guides[locale];
  const [error, setError] = useState("");
  const [selected, setSelected] = useState(0);
  const view = useRef<HTMLElement>(null);
  const chapter = chapters[selected];
  useEffect(() => {
    let active = true;
    let updated = false;
    const subscription = listen<Appearance>("guide-appearance", ({ payload }) => {
      updated = true;
      if (active) setAppearance(payload);
    });
    const read = () => {
      if (!active || updated) return;
      void invoke<Appearance>("guide_appearance").then(
        (value) => {
          if (active && !updated) setAppearance(value);
        },
        () => {},
      );
    };
    void subscription.then(read, read);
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
            <h1 id="usage-guide-title">{tr("使用指南")}</h1>
          </div>
          <button
            type="button"
            className="secondary"
            onClick={() => {
              setError("");
              void invoke("start_guide_tour").catch(() => setError(tr("暂时无法打开界面引导。")));
            }}
          >
            {tr("重看界面引导")}
          </button>
        </header>
        {error && <p role="alert">{error}</p>}
        <div className="usage-guide-layout">
          <nav aria-label={tr("指南目录")}>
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
