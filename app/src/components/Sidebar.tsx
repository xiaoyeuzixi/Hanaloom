import {
  ChartNoAxesColumn,
  ClipboardList,
  FolderPlus,
  ListPlus,
  MessageSquare,
  PanelLeftClose,
  Settings,
  SquarePen,
  UsersRound,
} from "lucide-react";
import { useMemo } from "react";
import brandIcon from "../../icon.png";
import { sessionGroups } from "../features/library/sessionHistory";
import type { Snapshot, View } from "../generated/contracts";
import { tr } from "../i18n.ts";
import { ProjectSessions } from "./ProjectSessions";

export const viewNames: Record<View, string> = {
  get chat() {
    return tr("会话");
  },
  get overview() {
    return tr("运行概览");
  },
  get sessions() {
    return tr("全部会话");
  },
  get tasks() {
    return tr("任务");
  },
  get teams() {
    return tr("团队");
  },
};
const navigation = [
  { id: "tasks", icon: ClipboardList },
  { id: "teams", icon: UsersRound },
  { id: "sessions", icon: MessageSquare },
] as const;

export function Sidebar({
  snapshot,
  busy,
  onNavigate,
  onCollapse,
  onAddProject,
  onNewChat,
  onNewTask,
  onSettings,
  updateHint,
  onOpenSession,
}: {
  snapshot: Snapshot | null;
  busy: boolean;
  onCollapse?: () => void;
  onNavigate: (view: View) => void;
  onAddProject: () => void;
  onNewChat: (projectId: string) => void;
  onNewTask: () => void;
  onSettings: () => void;
  updateHint: string;
  onOpenSession: (id: string) => void;
}) {
  const unavailable = !snapshot || busy;
  const noProject = tr("未关联项目");
  const groups = useMemo(
    () =>
      sessionGroups(
        snapshot?.projects ?? [],
        snapshot?.sessions ?? [],
        snapshot?.archivedProjects,
        noProject,
      ),
    [snapshot, noProject],
  );
  const focused =
    snapshot?.view === "chat" ? (snapshot.activeSessionId ?? snapshot.chatDraft?.id) : undefined;
  return (
    <aside id="app-navigation" className="sidebar" aria-label={tr("应用导航")}>
      <div className="brand">
        <img className="brand-mark" src={brandIcon} alt="" width={34} height={34} />
        <span className="brand-wordmark">{__APP_NAME__}</span>
        {onCollapse && (
          <button
            type="button"
            className="icon-button narrow-nav-close"
            onClick={onCollapse}
            aria-label={tr("收起导航")}
          >
            <PanelLeftClose size={17} aria-hidden="true" />
          </button>
        )}
      </div>
      <div className="sidebar-create">
        <button
          type="button"
          data-guide="new-chat"
          disabled={unavailable}
          onClick={() => onNewChat("")}
        >
          <SquarePen size={15} />
          {tr("新建会话")}
        </button>
        <button type="button" data-guide="new-task" disabled={unavailable} onClick={onNewTask}>
          <ListPlus size={16} />
          {tr("新建任务")}
        </button>
      </div>
      <nav className="primary-nav" aria-label={tr("主要功能")}>
        {navigation.map(({ id, icon: Icon }) => (
          <button
            type="button"
            key={id}
            data-guide={id === "teams" ? "teams" : undefined}
            className={`nav-row ${snapshot?.view === id ? "selected" : ""}`}
            aria-current={snapshot?.view === id ? "page" : undefined}
            disabled={busy || !snapshot}
            onClick={() => onNavigate(id)}
          >
            <Icon size={17} />
            <span>{viewNames[id]}</span>
          </button>
        ))}
      </nav>
      <div className="sidebar-section-heading">
        <h2>{tr("项目会话")}</h2>
        <button
          type="button"
          className="icon-button small"
          aria-label={tr("打开项目文件夹")}
          title={tr("打开项目文件夹")}
          disabled={unavailable}
          onClick={onAddProject}
        >
          <FolderPlus size={15} />
        </button>
      </div>
      <div className="conversation-groups">
        {groups.map((group) => {
          const draftId =
            snapshot?.chatDraft?.projectId === group.id ? snapshot.chatDraft.id : undefined;
          if (!group.id && !group.sessions.length && !draftId) return null;
          return (
            <ProjectSessions
              key={group.id}
              group={group}
              busy={unavailable}
              draftId={draftId}
              activeId={focused}
              onOpen={onOpenSession}
              onCreate={onNewChat}
              onResumeDraft={() => onNavigate("chat")}
            />
          );
        })}
      </div>
      <div className="sidebar-bottom">
        <button
          type="button"
          className="sidebar-setting"
          aria-current={snapshot?.view === "overview" ? "page" : undefined}
          disabled={unavailable}
          onClick={() => onNavigate("overview")}
        >
          <ChartNoAxesColumn className="overview-nav-icon" size={17} strokeWidth={1.75} />
          {tr("运行概览")}
        </button>
        <button
          type="button"
          className="sidebar-setting"
          data-guide="settings"
          onClick={onSettings}
        >
          <Settings size={17} />
          {tr("设置")}
          {updateHint && <span className="update-badge">{updateHint}</span>}
        </button>
      </div>
    </aside>
  );
}
