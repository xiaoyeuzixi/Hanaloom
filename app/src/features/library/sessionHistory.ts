import type { Command, Project, Session, Snapshot } from "../../generated/contracts";
import { tr } from "../../i18n.ts";

export type ApplyCommand = (command: Command) => Promise<Snapshot | null>;
export type HistoryItem = {
  kind: string;
  title: string;
  project: string;
  archivedProject?: Project;
  session: Session;
};

export function historyNameMatches(item: HistoryItem, term: string) {
  const member = item.session.members[0];
  return [item.title, item.project, member?.name, member?.runtime].some((text) =>
    text?.toLocaleLowerCase().includes(term),
  );
}

export function groupHistory(
  snapshot: Pick<Snapshot, "sessions" | "projects" | "archivedProjects">,
  archived: boolean,
) {
  const names = new Map(snapshot.projects.map((p) => [p.id, p.name]));
  const hidden = new Map(snapshot.archivedProjects.map((p) => [p.id, p]));
  const items: HistoryItem[] = [];
  const kind = archived ? tr("已归档") : tr("会话");
  for (const session of snapshot.sessions.slice().reverse()) {
    const archivedProject = hidden.get(session.projectId);
    if (Boolean(session.archived || archivedProject) !== archived) continue;
    items.push({
      kind,
      title: session.title,
      session,
      archivedProject,
      project: archivedProject?.name ?? names.get(session.projectId) ?? tr("未关联项目"),
    });
  }
  return items.length ? [{ kind, items }] : [];
}

export type ConversationLink = Pick<Session, "id" | "title">;

export function sessionGroups(
  projects: Project[],
  sessions: Session[],
  archivedProjects: Project[] = [],
  noProject = tr("未关联项目"),
) {
  const groups = [...projects, { id: "", name: noProject, path: "" }].map((p) => ({
    ...p,
    sessions: [] as ConversationLink[],
  }));
  const byId = new Map(groups.map((g) => [g.id, g]));
  const hidden = new Set(archivedProjects.map((p) => p.id));
  for (const session of sessions.slice().reverse()) {
    if (session.archived || hidden.has(session.projectId)) continue;
    const group = byId.get(session.projectId) ?? byId.get("");
    if (!group) continue;
    group.sessions.push({ id: session.id, title: session.title });
  }
  return groups;
}
