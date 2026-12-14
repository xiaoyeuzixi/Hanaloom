import { ChevronRight, Folder, MessagesSquare, Plus } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import type { ConversationLink } from "../features/library/sessionHistory";
import { tr } from "../i18n.ts";
import { RecordRow } from "./RecordMenu";

export function ProjectSessions({
  group,
  activeId,
  draftId,
  busy,
  onOpen,
  onCreate,
  onResumeDraft,
}: {
  group: { id: string; name: string; path: string; sessions: ConversationLink[] };
  activeId?: string;
  draftId?: string;
  busy: boolean;
  onOpen: (id: string) => void;
  onCreate?: (id: string) => void;
  onResumeDraft: () => void;
}) {
  const activeHere =
    (draftId && activeId === draftId) || group.sessions.some((s) => s.id === activeId)
      ? activeId
      : undefined;
  const [expanded, setExpanded] = useState(Boolean(activeHere));
  const list = useRef<HTMLDivElement>(null);
  const listId = useId();
  useEffect(() => {
    if (!activeHere) return;
    setExpanded(true);
    const frame = requestAnimationFrame(() => {
      list.current?.querySelector('[aria-current="page"]')?.scrollIntoView({ block: "nearest" });
    });
    return () => cancelAnimationFrame(frame);
  }, [activeHere]);
  const Icon = group.id ? Folder : MessagesSquare;

  return (
    <section
      className="conversation-group"
      aria-label={group.name}
      data-current={activeHere ? "" : undefined}
    >
      <RecordRow
        className="group-header"
        disabled={busy}
        target={group.id ? { kind: "project", id: group.id, name: group.name } : undefined}
      >
        <button
          type="button"
          className="group-toggle"
          aria-expanded={expanded}
          aria-controls={listId}
          title={group.path || group.name}
          onClick={() => setExpanded(!expanded)}
        >
          <ChevronRight className="group-chevron" size={12} />
          <Icon size={15} />
          <span>{group.name}</span>
        </button>
        {onCreate && (
          <button
            type="button"
            className="icon-button group-add"
            disabled={busy}
            aria-label={tr("在「{0}」新建会话", group.name)}
            title={tr("新建会话")}
            onClick={() => onCreate(group.id)}
          >
            <Plus size={14} />
          </button>
        )}
      </RecordRow>
      <div className="group-sessions" id={listId} ref={list} hidden={!expanded}>
        {draftId && (
          <button
            type="button"
            className="conversation-link"
            aria-current={activeId === draftId ? "page" : undefined}
            disabled={busy}
            onClick={onResumeDraft}
          >
            {tr("新会话")}
          </button>
        )}
        {expanded &&
          group.sessions.map(({ id, title }) => (
            <RecordRow
              className="conversation-row"
              key={id}
              target={{ kind: "session", id, name: title }}
              disabled={busy}
            >
              <button
                type="button"
                className="conversation-link"
                title={title}
                disabled={busy}
                aria-current={activeId === id ? "page" : undefined}
                onClick={() => onOpen(id)}
              >
                {title}
              </button>
            </RecordRow>
          ))}
        {!group.sessions.length && !draftId && onCreate && (
          <button
            type="button"
            className="conversation-link empty-group"
            disabled={busy}
            onClick={() => onCreate(group.id)}
          >
            {tr("开始第一条会话")}
          </button>
        )}
      </div>
    </section>
  );
}
