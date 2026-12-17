import { invoke } from "@tauri-apps/api/core";
import { Folder, MessageSquare, Plus } from "lucide-react";
import { useEffect, useState } from "react";
import { Modal } from "../../components/Modal";
import { RecordRow } from "../../components/RecordMenu";
import type { Member, Session, Snapshot } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { errorMessage, native } from "../../state/useApplication";
import { createMember, MemberEditor } from "../team/MemberEditor";
import { HistoryMatches } from "./HistoryMatches";
import { type ApplyCommand, groupHistory, historyNameMatches } from "./sessionHistory";

export function Sessions({
  snapshot,
  busy,
  apply,
  onEditing,
  onOpen,
  onError,
}: {
  snapshot: Snapshot;
  busy: boolean;
  apply: ApplyCommand;
  onOpen: (id: string, sequence?: number | null) => void;
  onEditing: (active: boolean) => void;
  onError: (message: string) => void;
}) {
  const { initialAgent } = useIntegrations();
  const [query, setQuery] = useState("");
  const [archived, setArchived] = useState(false);
  const [draft, setDraft] = useState<Session | null>(null);
  const [original, setOriginal] = useState<Session | null>(null);
  const [editingMember, setEditingMember] = useState<Member | null>(null);
  useEffect(() => {
    onEditing(draft !== null);
    return () => onEditing(false);
  }, [draft, onEditing]);
  const [reportError, setReportError] = useState("");
  const [reportAvailable, setReportAvailable] = useState(false);
  useEffect(() => {
    if (!native || snapshot.view !== "sessions") return;
    let visible = true;
    void invoke<boolean>("validation_report_available")
      .then((available) => {
        if (visible) setReportAvailable(available);
      })
      .catch(() => {
        if (visible) setReportAvailable(false);
      });
    return () => {
      visible = false;
    };
  }, [snapshot.view]);
  if (snapshot.view !== "sessions" && !draft) return null;
  const groups = groupHistory(snapshot, archived);
  const term = query.trim().toLocaleLowerCase();
  const matches = term
    ? groups
        .map((group) => ({
          ...group,
          items: group.items.filter((item) => historyNameMatches(item, term)),
        }))
        .filter((g) => g.items.length)
    : groups;
  const bodySearch = native && !!term && snapshot.view === "sessions";
  const projects = archived
    ? snapshot.archivedProjects.filter((p) => p.name.toLocaleLowerCase().includes(term))
    : [];
  return (
    <section className="library-page">
      <div className="page-heading">
        <div>
          <h1>{tr("全部会话")}</h1>
        </div>
        <button
          className="primary"
          type="button"
          disabled={busy}
          onClick={() =>
            setDraft({
              id: crypto.randomUUID(),
              title: tr("新会话"),
              projectId: "",
              members: [{ ...createMember("助手"), ...initialAgent }],
              archived: false,
            })
          }
        >
          <Plus size={16} />
          {tr("新建会话")}
        </button>
      </div>
      <div className="library-toolbar history-toolbar">
        <input
          className="library-search"
          aria-label={tr("搜索会话")}
          placeholder={tr("搜索会话、项目或聊天正文")}
          value={query}
          onChange={(e) => setQuery(Array.from(e.target.value).slice(0, 128).join(""))}
        />
        {reportAvailable && (
          <button
            type="button"
            className="text-button"
            onClick={async () => {
              try {
                await invoke("validation_report");
                setReportError("");
              } catch (e) {
                setReportError(errorMessage(e));
              }
            }}
          >
            {tr("本机测试记录")}
          </button>
        )}
        <button
          type="button"
          className="secondary"
          aria-pressed={archived}
          onClick={() => setArchived(!archived)}
        >
          {archived ? tr("返回进行中的会话") : tr("已归档")}
        </button>
      </div>
      {reportError && <p role="alert">{reportError}</p>}
      {projects.length > 0 && (
        <section className="session-library-group" aria-label={tr("已归档项目")}>
          <h2>
            {tr("已归档项目 ·")} {projects.length}
          </h2>
          <div className="library-list">
            {projects.map((p) => (
              <RecordRow
                className="library-row"
                key={p.id}
                target={{ kind: "project", id: p.id, name: p.name, archived: true }}
                disabled={busy}
              >
                <Folder size={20} />
                <span className="library-row-main">
                  <strong>{p.name}</strong>
                </span>
              </RecordRow>
            ))}
          </div>
        </section>
      )}
      {matches.map((group) => (
        <section className="session-library-group" key={group.kind} aria-label={group.kind}>
          <h2>
            {group.kind} · {group.items.length}
          </h2>
          <div className="library-list">
            {group.items.map(({ session, title, project, archivedProject }) => (
              <RecordRow
                className="library-row"
                key={session.id}
                disabled={busy}
                target={{
                  kind: "session",
                  id: session.id,
                  name: title,
                  archived,
                  parent: archivedProject,
                }}
              >
                <MessageSquare size={20} />
                <button
                  className="library-row-main"
                  type="button"
                  onClick={() => onOpen(session.id)}
                >
                  <strong>{title}</strong>
                  <span>
                    {project}
                    {session.members[0] && ` · ${session.members[0].name}`}
                  </span>
                </button>
                {session && !archived && (
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => {
                      setOriginal(session);
                      setDraft(structuredClone(session));
                    }}
                  >
                    {tr("编辑")}
                  </button>
                )}
              </RecordRow>
            ))}
          </div>
        </section>
      ))}
      {bodySearch && (
        <HistoryMatches
          key={JSON.stringify([query.trim(), archived])}
          query={query.trim()}
          items={
            new Map(
              groups.flatMap((group) =>
                group.items.flatMap((item) => {
                  const id = item.session.id;
                  return id ? [[id, item] as const] : [];
                }),
              ),
            )
          }
          archived={archived}
          hasNames={!!matches.length || !!projects.length}
          onOpen={onOpen}
        />
      )}
      {!bodySearch && !matches.length && !projects.length && (
        <p className="empty-state">
          {query
            ? tr("没有符合条件的会话")
            : archived
              ? tr("没有已归档会话")
              : tr("还没有会话记录")}
        </p>
      )}
      {draft && (
        <Modal
          title={snapshot.sessions.some((s) => s.id === draft.id) ? tr("编辑会话") : tr("创建会话")}
          icon={MessageSquare}
          onClose={() => setDraft(null)}
        >
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (
                original?.id === draft.id &&
                JSON.stringify(snapshot.sessions.find((s) => s.id === draft.id)) !==
                  JSON.stringify(original)
              ) {
                onError(tr("会话已由其他入口更新，请重新核对后保存。"));
                return;
              }
              const command =
                original?.id === draft.id &&
                original.projectId === draft.projectId &&
                JSON.stringify(original.members) === JSON.stringify(draft.members)
                  ? ({ type: "renameSession", sessionId: draft.id, title: draft.title } as const)
                  : ({ type: "saveSession", session: draft } as const);
              void apply(command).then((result) => {
                if (result) {
                  onOpen(draft.id);
                  setDraft(null);
                }
              });
            }}
          >
            <div className="dialog-body">
              <label className="model-field">
                {tr("会话名称")}
                <input
                  required
                  maxLength={120}
                  value={draft.title}
                  onChange={(e) => setDraft({ ...draft, title: e.target.value })}
                />
              </label>
              <label className="model-field">
                {tr("工作项目")}
                <select
                  value={draft.projectId}
                  onChange={(e) => setDraft({ ...draft, projectId: e.target.value })}
                >
                  <option value="">{tr("不使用项目")}</option>
                  {snapshot.projects.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name}
                    </option>
                  ))}
                </select>
              </label>
              <div className="session-members">
                {draft.members.map((member) => (
                  <button
                    key={member.id}
                    className="secondary"
                    type="button"
                    onClick={() => setEditingMember(member)}
                  >
                    {tr("设置{0}的工具与模型", member.name)}
                  </button>
                ))}
              </div>
            </div>
            <footer className="modal-actions">
              <button className="secondary" type="button" onClick={() => setDraft(null)}>
                {tr("取消")}
              </button>
              <button className="primary" type="submit" disabled={busy}>
                {tr("保存会话")}
              </button>
            </footer>
          </form>
        </Modal>
      )}
      {draft && editingMember && (
        <MemberEditor
          key={editingMember.id}
          member={editingMember}
          onClose={() => setEditingMember(null)}
          onSave={(member) => {
            setDraft({
              ...draft,
              members: draft.members.map((m) => (m.id === member.id ? member : m)),
            });
            setEditingMember(null);
          }}
        />
      )}
    </section>
  );
}
