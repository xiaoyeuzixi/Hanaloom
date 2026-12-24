import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  FileDiff,
  Files,
  FileText,
  Folder,
  FolderOpen,
  Folders,
  Globe,
  Monitor,
  PanelRightClose,
  PanelRightOpen,
  Pin,
  PinOff,
  RefreshCw,
  Square,
  UsersRound,
  X,
} from "lucide-react";
import {
  type CSSProperties,
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { CompactSelect } from "../../components/CompactSelect";
import { ContextMenu } from "../../components/ContextMenu";
import type { DesktopTools, Snapshot, TurnFile, WorkspaceAction } from "../../generated/contracts";
import { currentLocale, tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { TaskActivity } from "../chat/TaskActivity";
import { StudioButton } from "../studio/Studio";
import { BrowserControls, TaskBrowserViews, useBrowserControl } from "./BrowserControl";
import { BrowserPane } from "./BrowserPane";
import { ControlHistory } from "./ControlHistory";
import { DesktopPane, useDesktopControl } from "./DesktopPane";
import { type CloseMode, useDocumentTabs } from "./documentTabs";
import { type FileMenuRequest, fileMenuEvents, WorkspaceLinks } from "./fileMenu";
import { ChangeBadge, ReviewContext } from "./TurnChanges";
import {
  Changes,
  type FileLocation,
  FilePreview,
  FileTree,
  useWorkspaceRead,
} from "./WorkspaceFiles";
import { WorkspaceTabs } from "./WorkspaceTabs";
import "./workspace.css";

type Tab = "团队" | "文件" | "变更" | "浏览器" | "桌面";
const workspaceTabs: Tab[] = ["团队", "文件", "变更", "浏览器", "桌面"];
function tabLabel(name: Tab) {
  if (currentLocale() === "en" && name === "文件") return "Files";
  if (currentLocale() === "en" && name === "团队") return "Team";
  return tr(name);
}
const tabIcons = {
  团队: UsersRound,
  文件: FolderOpen,
  变更: FileDiff,
  浏览器: Globe,
  桌面: Monitor,
};
const widthPreference = "hanaloom.workspace.width";
function initialWidth() {
  try {
    const saved = Number(localStorage.getItem(widthPreference));
    if (Number.isFinite(saved) && saved >= 248 && saved <= 960) return saved;
  } catch {
    /* 窗口存储不可用时使用初始宽度。 */
  }
  return 382;
}
const Trigger = createContext<ReactNode>(null);
export const WorkspaceToggle = () => useContext(Trigger);

export function ConversationWorkspace({
  snapshot,
  openSession,
  session,
  project,
  projectPath,
  onError,
  building,
  visible,
  archived,
  tools,
  chooseProject,
  children,
}: {
  snapshot: Snapshot;
  openSession: (id: string) => void;
  session: string;
  project: string;
  projectPath: string;
  onError: (message: string) => void;
  building: boolean;
  visible: boolean;
  archived: boolean;
  tools: DesktopTools;
  chooseProject?: () => void;
  children: ReactNode;
}) {
  const related = snapshot.tasks
    .filter((t) => t.sessionId === session || t.source?.sessionId === session)
    .reverse();
  const newest = related[0]?.sessionId;
  const [lastTask, setLastTask] = useState(newest);
  const [open, setOpen] = useState(() => !!newest && window.innerWidth >= 1080);
  const browserControl = !__MACOS__ && tools.hanaloomTools && tools.browserControl;
  const desktopControl = !__MACOS__ && tools.hanaloomTools && tools.desktopControl;
  const browser = useBrowserControl(session, visible && !archived && browserControl);
  const tabs = workspaceTabs
    .filter((name) => name !== "团队" || !!newest)
    .filter(
      (name) =>
        name !== "浏览器" || (!__MACOS__ && (tools.builtinBrowser || browser.taskPages.length > 0)),
    )
    .filter((name) => name !== "桌面" || desktopControl);
  const [chosenTab, setTab] = useState<Tab>(() => {
    if (newest) return "团队";
    try {
      return (
        workspaceTabs.find((t) => t === sessionStorage.getItem(`hanaloom.worktab.${session}`)) ??
        "文件"
      );
    } catch {
      return "文件";
    }
  });
  if (lastTask !== newest) {
    setLastTask(newest);
    if (newest && !open) {
      setTab("团队");
      if (visible && window.innerWidth >= 1080) setOpen(true);
    }
  }
  const tab = tabs.includes(chosenTab) ? chosenTab : "文件";
  const [root, setRoot] = useState("project");
  const docs = useDocumentTabs(project);
  const [tree, setTree] = useState(false);
  const [shownProject, setShownProject] = useState(project);
  if (shownProject !== project) {
    setShownProject(project);
    setTree(false);
    setRoot("project");
  }
  const [width, setWidth] = useState(initialWidth);
  const [dragging, setDragging] = useState(false);
  const dragOffset = useRef(0);
  const [reviewRun, setReviewRun] = useState<string>();
  const [reviewScope, setReviewScope] = useState<"session" | "project">("session");
  const [fileMenu, setFileMenu] = useState<FileMenuRequest | null>(null);
  const closeFileMenu = useCallback(() => setFileMenu(null), []);
  const [refresh, setRefresh] = useState(0);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLElement>(null);
  const active = open && visible;
  const desktop = useDesktopControl(session, visible && !archived && desktopControl);
  const desktopTarget = desktopControl ? desktop.state?.target : undefined;
  const fileTab = tab === "文件" || tab === "变更";
  const scope = { session, project, root, refresh, enabled: active && fileTab };
  const review = useWorkspaceRead(
    { ...scope, root: "project", enabled: visible && !!project, live: building },
    { kind: "turnChanges" },
  );
  const turnFiles = review?.data?.kind === "turnChanges" ? review.data.files : undefined;
  const { runs, delegated } = useMemo(() => {
    const runs = new Map<string, TurnFile[]>();
    const delegated = new Map<string, TurnFile[]>();
    for (const file of turnFiles ?? []) {
      const files = runs.get(file.runId);
      if (files) files.push(file);
      else runs.set(file.runId, [file]);
      if (file.sourceRun) {
        const linked = delegated.get(file.sourceRun);
        if (linked) linked.push(file);
        else delegated.set(file.sourceRun, [file]);
      }
    }
    return { runs, delegated };
  }, [turnFiles]);
  function showReview(file?: TurnFile, run?: string) {
    setRoot("project");
    setReviewScope("session");
    setReviewRun(file?.runId ?? run);
    if (file) docs.open("变更", "project", { path: file.path, turn: file });
    else docs.select("变更");
    selectTab("变更");
    setOpen(true);
  }
  useEffect(() => {
    let alive = true;
    const opened = listen<string>("browser-reveal", (event) => {
      if (alive && tools.builtinBrowser && event.payload === session) {
        setTab("浏览器");
        setOpen(true);
      }
    }).catch(() => undefined);
    const changed = listen<string>("workspace-changed", (event) => {
      if (alive && event.payload === session) setRefresh((v) => v + 1);
    }).catch(() => undefined);
    return () => {
      alive = false;
      for (const subscription of [opened, changed]) {
        void subscription.then((off) => off?.()).catch(() => {});
      }
    };
  }, [session, tools.builtinBrowser]);
  const roots = useWorkspaceRead(
    { ...scope, root: "project" },
    active && fileTab ? { kind: "roots" } : null,
  );
  const options = roots?.data?.kind === "roots" ? roots.data.roots : [];
  const missingRoot =
    root !== "project" &&
    roots?.data?.kind === "roots" &&
    !options.some((option) => option.id === root);
  function selectTab(next: Tab) {
    closeFileMenu();
    setTab(next);
    try {
      sessionStorage.setItem(`hanaloom.worktab.${session}`, next);
    } catch {
      /* 当前窗口仍可使用页签。 */
    }
  }
  function close() {
    closeFileMenu();
    setOpen(false);
    trigger.current?.focus();
  }
  useEffect(() => {
    if (!active) return;
    const tabButton = panel.current?.querySelector<HTMLButtonElement>(
      '.workspace-tabs [aria-selected="true"]',
    );
    tabButton?.focus({ preventScroll: true });
  }, [active]);
  function resize(value: number, save = false) {
    const available = panel.current?.parentElement?.clientWidth ?? 960;
    const maximum = Math.floor(available * (available <= 780 ? 0.94 : 0.65));
    const next = Math.min(maximum, 960, Math.max(248, Math.round(value)));
    setWidth(next);
    if (save) {
      try {
        localStorage.setItem(widthPreference, String(next));
      } catch {
        /* 当前窗口保留已调整的宽度。 */
      }
    }
  }
  const documents = docs.tabs.filter((t) => t.section === tab && t.root === root);
  const pinned = docs.pinned.filter((t) => t.section === tab && t.root === root);
  const menuDoc = documents.find((t) => t.id === fileMenu?.tabId);
  const isPinned = pinned.some((t) => t.id === menuDoc?.id);
  function tabAction(mode: CloseMode | "pin") {
    if (!menuDoc) return;
    closeFileMenu();
    if (mode === "pin") docs.pin(menuDoc);
    else docs.close(menuDoc.id, mode);
    requestAnimationFrame(() => {
      const target = panel.current?.querySelector<HTMLButtonElement>(
        '.worktab [role="tab"][tabindex="0"], .workspace-panes .document-index:not([hidden]) button',
      );
      target?.focus({ preventScroll: true });
    });
  }
  const file = fileTab ? documents.find((t) => t.id === docs.selected[tab]) : undefined;
  function openDocument(f: FileLocation) {
    closeFileMenu();
    if (fileTab) docs.open(tab, root, f);
    if (panel.current && panel.current.clientWidth < 540) setTree(false);
  }
  function openWorkspaceFile(id: string, path: string) {
    setRoot(id);
    docs.open("文件", id, { path });
    selectTab("文件");
    setOpen(true);
  }
  async function revealLocation(request: FileMenuRequest) {
    request.trigger.focus({ preventScroll: true });
    closeFileMenu();
    try {
      const action: WorkspaceAction = { kind: "reveal", path: request.path, root: request.root };
      await invoke("workspace_action", { sessionId: session, projectId: project, action });
    } catch (e) {
      onError(errorMessage(e));
    }
  }
  const triggerButton = (
    <button
      ref={trigger}
      type="button"
      className="icon-button workspace-toggle"
      data-guide="workspace"
      aria-label={open ? tr("收起会话侧栏") : tr("打开会话侧栏")}
      title={open ? tr("收起会话侧栏") : tr("打开会话侧栏")}
      aria-expanded={open}
      aria-controls="conversation-workspace"
      onClick={() => (open ? close() : setOpen(true))}
    >
      {open ? <PanelRightClose size={18} /> : <PanelRightOpen size={18} />}
    </button>
  );
  return (
    <ReviewContext.Provider
      value={{ session, project, runs, delegated, show: showReview, openFile: openWorkspaceFile }}
    >
      <Trigger.Provider
        value={
          <>
            <ChangeBadge />
            {(!active || tab !== "浏览器") && (
              <BrowserControls
                control={browser}
                showPage={() => {
                  selectTab("浏览器");
                  setOpen(true);
                }}
              />
            )}
            {!archived && desktopTarget?.agentEnabled && (!active || tab !== "桌面") && (
              <div className="desktop-header-control">
                <button
                  type="button"
                  className="text-button desktop-header-target"
                  title={desktopTarget.window.title}
                  onClick={() => {
                    selectTab("桌面");
                    setOpen(true);
                  }}
                >
                  <Monitor size={13} aria-hidden="true" />
                  <span className="desktop-header-label">
                    {desktopTarget.member ?? tr("桌面操控")} · {desktopTarget.window.title}
                  </span>
                </button>
                <button
                  type="button"
                  className="icon-button small"
                  aria-label={tr("停止桌面操控")}
                  title={tr("停止桌面操控")}
                  disabled={!!desktop.busy}
                  onClick={() => void desktop.run({ kind: "stop" })}
                >
                  <Square size={12} aria-hidden="true" />
                </button>
              </div>
            )}
            {!archived && visible && (
              <StudioButton snapshot={snapshot} sessionId={session} openSession={openSession} />
            )}
            {triggerButton}
          </>
        }
      >
        <WorkspaceLinks.Provider
          value={{ projectPath, open: openWorkspaceFile, menu: setFileMenu }}
        >
          <div
            className={`chat-route${active ? " workspace-open" : ""}${dragging ? " workspace-resizing" : ""}`}
            hidden={!visible}
            style={{ "--workspace-width": `${width}px` } as CSSProperties}
          >
            {children}
            {active && (
              <aside
                id="conversation-workspace"
                className="conversation-workspace"
                ref={panel}
                aria-label={tr("会话侧栏")}
                onKeyDown={(e) => {
                  if (
                    e.key === "Escape" &&
                    !e.defaultPrevented &&
                    e.target instanceof Node &&
                    e.currentTarget.contains(e.target)
                  ) {
                    e.stopPropagation();
                    close();
                  }
                }}
              >
                <button
                  type="button"
                  className="workspace-divider"
                  aria-label={tr("调整会话侧栏宽度")}
                  title={tr("拖动或按左右方向键调整宽度")}
                  onKeyDown={(e) => {
                    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
                      e.preventDefault();
                      resize(
                        (panel.current?.getBoundingClientRect().width ?? width) +
                          (e.key === "ArrowLeft" ? 16 : -16),
                        true,
                      );
                    }
                  }}
                  onPointerDown={(e) => {
                    if (e.button !== 0 || !panel.current) return;
                    e.preventDefault();
                    dragOffset.current = e.clientX - panel.current.getBoundingClientRect().left;
                    e.currentTarget.setPointerCapture(e.pointerId);
                    setDragging(true);
                  }}
                  onPointerMove={(e) => {
                    if (e.currentTarget.hasPointerCapture(e.pointerId) && panel.current)
                      resize(
                        panel.current.getBoundingClientRect().right -
                          e.clientX +
                          dragOffset.current,
                      );
                  }}
                  onPointerUp={(e) => {
                    if (e.currentTarget.hasPointerCapture(e.pointerId) && panel.current) {
                      resize(
                        panel.current.getBoundingClientRect().right -
                          e.clientX +
                          dragOffset.current,
                        true,
                      );
                      e.currentTarget.releasePointerCapture(e.pointerId);
                    }
                  }}
                  onLostPointerCapture={() => setDragging(false)}
                />
                <div className="workspace-bar">
                  <div className="workspace-tabs" role="tablist" aria-label={tr("会话侧栏内容")}>
                    {tabs.map((name, index) => {
                      const Icon = tabIcons[name];
                      return (
                        <button
                          key={name}
                          type="button"
                          id={`workspace-tab-${index}`}
                          role="tab"
                          aria-selected={tab === name}
                          aria-controls="workspace-content"
                          tabIndex={name === tab ? 0 : -1}
                          onClick={() => selectTab(name)}
                          onKeyDown={(e) => {
                            const next = {
                              ArrowLeft: (index + tabs.length - 1) % tabs.length,
                              ArrowRight: (index + 1) % tabs.length,
                              Home: 0,
                              End: tabs.length - 1,
                            }[e.key];
                            if (next !== undefined) {
                              e.preventDefault();
                              selectTab(tabs[next] ?? name);
                              document.getElementById(`workspace-tab-${next}`)?.focus();
                            }
                          }}
                        >
                          <Icon size={15} aria-hidden="true" />
                          {tabLabel(name)}
                        </button>
                      );
                    })}
                  </div>
                  {fileTab && (
                    <>
                      {file && (
                        <button
                          className="icon-button small tree-toggle"
                          type="button"
                          aria-label={tr("文件夹导航")}
                          title={tr("文件夹导航")}
                          aria-pressed={tree}
                          onClick={() => setTree(!tree)}
                        >
                          <Folders size={16} />
                        </button>
                      )}
                      <button
                        className="icon-button small"
                        type="button"
                        aria-label={tr("刷新文件和变更")}
                        title={tr("刷新")}
                        onClick={() => setRefresh((n) => n + 1)}
                      >
                        <RefreshCw size={14} />
                      </button>
                    </>
                  )}
                  {(tab === "浏览器" || tab === "桌面") && (
                    <ControlHistory key={session} session={session} />
                  )}
                </div>
                <div
                  className="workspace-content"
                  id="workspace-content"
                  role="tabpanel"
                  aria-labelledby={`workspace-tab-${tabs.indexOf(tab)}`}
                >
                  {tab === "团队" ? (
                    <div className="task-panel">
                      {related.map((task) => (
                        <TaskActivity
                          key={task.sessionId}
                          task={task}
                          snapshot={snapshot}
                          open={openSession}
                        />
                      ))}
                    </div>
                  ) : tab === "浏览器" ? (
                    <TaskBrowserViews key={session} control={browser} manual={tools.builtinBrowser}>
                      <BrowserControls control={browser} inside />
                      {tools.builtinBrowser && (
                        <BrowserPane
                          session={session}
                          controllable={
                            browserControl &&
                            !archived &&
                            (!browser.target || browser.target.kind === "builtin")
                          }
                        />
                      )}
                    </TaskBrowserViews>
                  ) : tab === "桌面" ? (
                    <DesktopPane
                      key={session}
                      session={session}
                      control={desktop}
                      archived={archived}
                    />
                  ) : (
                    <>
                      {!missingRoot && options.length > 0 && (!file || options.length > 1) && (
                        <fieldset
                          className="workspace-root"
                          aria-label={tr("工作区根目录")}
                          {...fileMenuEvents("", setFileMenu, root)}
                        >
                          <Folder size={15} aria-hidden="true" />
                          {options.length === 1 ? (
                            tab === "文件" ? (
                              <button
                                type="button"
                                className="workspace-root-menu"
                                aria-haspopup="menu"
                                aria-keyshortcuts="Shift+F10"
                                onClick={(e) =>
                                  setFileMenu({ path: "", root, trigger: e.currentTarget })
                                }
                              >
                                <strong>{options[0]?.name}</strong>
                              </button>
                            ) : (
                              <strong>{options[0]?.name}</strong>
                            )
                          ) : (
                            <CompactSelect
                              aria-label={tr("工作树")}
                              label={options.find((r) => r.id === root)?.name ?? tr("选择工作树")}
                              value={root}
                              onValueChange={(id) => {
                                closeFileMenu();
                                setRoot(id);
                                docs.select("文件");
                                docs.select("变更");
                              }}
                            >
                              {options.map((r) => (
                                <option value={r.id} key={r.id}>
                                  {r.name}
                                  {r.id !== "project" &&
                                  options.filter((o) => o.name === r.name).length > 1
                                    ? ` · ${r.id.slice(0, 6)}`
                                    : ""}
                                </option>
                              ))}
                            </CompactSelect>
                          )}
                        </fieldset>
                      )}
                      {missingRoot ? (
                        <div className="workspace-empty">
                          <p>{tr("成员工作树已清理或不可访问。")}</p>
                          <button
                            type="button"
                            className="text-button"
                            onClick={() => setRoot("project")}
                          >
                            {tr("查看项目文件")}
                          </button>
                        </div>
                      ) : roots?.error ? (
                        <p className="workspace-note" role="alert">
                          {roots.error}
                        </p>
                      ) : !project && !options.length ? (
                        <div className="workspace-empty">
                          <Files size={25} />
                          <p>{tr("此会话尚未关联项目")}</p>
                          {newest && (
                            <button
                              type="button"
                              className="text-button"
                              onClick={() => selectTab("团队")}
                            >
                              {tr("查看团队项目")}
                            </button>
                          )}
                          {chooseProject && (
                            <button type="button" className="text-button" onClick={chooseProject}>
                              {tr("选择项目")}
                            </button>
                          )}
                        </div>
                      ) : !options.length ? (
                        <p className="workspace-note" role="status">
                          {tr("正在读取工作区…")}
                        </p>
                      ) : (
                        <>
                          {pinned.length > 0 && (
                            <div
                              className="worktab-pins"
                              role="toolbar"
                              aria-label={tr("侧边栏置顶")}
                            >
                              {pinned.map((d) => (
                                <span key={d.id}>
                                  <button
                                    type="button"
                                    title={d.path}
                                    onClick={() => docs.open(d.section, d.root, d)}
                                  >
                                    <Pin size={12} />
                                    <span>{d.path.split("/").at(-1)}</span>
                                  </button>
                                  <button
                                    type="button"
                                    aria-label={tr("取消置顶 {0}", d.path)}
                                    title={tr("取消置顶")}
                                    onClick={() => docs.pin(d)}
                                  >
                                    <X size={12} />
                                  </button>
                                </span>
                              ))}
                            </div>
                          )}
                          {documents.length > 0 && (
                            <WorkspaceTabs
                              label={tr("已打开的文件和文件夹")}
                              selected={file?.id}
                              items={documents.map((d) => ({
                                id: d.id,
                                label: d.path.split("/").at(-1) ?? d.path,
                                title: d.path,
                                file: { path: d.path, root: d.root },
                                icon: d.directory ? (
                                  <Folder size={14} />
                                ) : d.turn || d.group ? (
                                  <FileDiff size={14} />
                                ) : (
                                  <FileText size={14} />
                                ),
                              }))}
                              select={(id) => docs.select(tab, id)}
                              close={(id) => docs.close(id)}
                            />
                          )}
                          <div className="workspace-panes" data-tree={tree && !!file}>
                            <div
                              className="workspace-scroll document-index"
                              key={`${root}/${tab}`}
                              hidden={!!file && !tree}
                            >
                              {tab === "文件" ? (
                                <FileTree
                                  scope={{ ...scope, enabled: scope.enabled && (!file || tree) }}
                                  onFile={openDocument}
                                  onMenu={setFileMenu}
                                />
                              ) : (
                                <Changes
                                  asTree={tree && !!file}
                                  mode={reviewScope}
                                  run={reviewRun}
                                  clear={() => setReviewRun(undefined)}
                                  onMode={(kind) => {
                                    setReviewScope(kind);
                                    setReviewRun(undefined);
                                  }}
                                  onTurnFile={(f) =>
                                    f.image
                                      ? openWorkspaceFile("project", f.path)
                                      : openDocument({ path: f.path, turn: f })
                                  }
                                  scope={{ ...scope, enabled: scope.enabled && (!file || tree) }}
                                  onFile={openDocument}
                                />
                              )}
                            </div>
                            {documents.map((doc) => {
                              const enabled = doc.id === file?.id;
                              const viewScope = { ...scope, enabled: scope.enabled && enabled };
                              return (
                                <div
                                  key={doc.id}
                                  className="workspace-scroll document-preview"
                                  hidden={!enabled}
                                >
                                  {doc.directory ? (
                                    <>
                                      <div className="folder-heading">
                                        <button
                                          className="icon-button"
                                          type="button"
                                          aria-label={tr("返回列表")}
                                          onClick={() => docs.select(tab)}
                                        >
                                          <FolderOpen size={16} />
                                        </button>
                                        <strong
                                          title={doc.path}
                                          {...fileMenuEvents(doc.path, setFileMenu, doc.root)}
                                        >
                                          {doc.path}
                                        </strong>
                                      </div>
                                      <FileTree
                                        scope={viewScope}
                                        path={doc.path}
                                        onFile={openDocument}
                                        onMenu={setFileMenu}
                                      />
                                    </>
                                  ) : (
                                    <FilePreview
                                      scope={viewScope}
                                      file={doc}
                                      back={() => docs.select(tab)}
                                    />
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        </>
                      )}
                    </>
                  )}
                </div>
              </aside>
            )}
            {visible && fileMenu && (
              <ContextMenu
                anchor={fileMenu}
                id="workspace-file-menu"
                label={menuDoc ? tr("标签页操作") : tr("文件位置操作")}
                close={closeFileMenu}
              >
                {menuDoc && (
                  <>
                    <button
                      type="button"
                      role="menuitem"
                      tabIndex={-1}
                      onClick={() => tabAction("pin")}
                    >
                      {isPinned ? <PinOff size={15} /> : <Pin size={15} />}
                      {isPinned ? tr("取消置顶") : tr("置顶到侧边栏")}
                    </button>
                    <hr />
                    {(
                      [
                        ["one", tr("关闭"), false],
                        ["others", tr("关闭其他标签页"), documents.length < 2],
                        ["right", tr("关闭右侧标签页"), documents.at(-1) === menuDoc],
                        ["all", tr("关闭所有标签页"), false],
                      ] as const
                    ).map(([mode, label, disabled]) => (
                      <button
                        key={mode}
                        type="button"
                        role="menuitem"
                        tabIndex={-1}
                        disabled={disabled}
                        onClick={() => tabAction(mode)}
                      >
                        <X size={14} />
                        {label}
                      </button>
                    ))}
                    <hr />
                  </>
                )}
                <button
                  type="button"
                  role="menuitem"
                  tabIndex={-1}
                  onClick={() => void revealLocation(fileMenu)}
                >
                  <FolderOpen size={15} aria-hidden="true" />
                  {tr("打开文件所在位置")}
                </button>
              </ContextMenu>
            )}
          </div>
        </WorkspaceLinks.Provider>
      </Trigger.Provider>
    </ReviewContext.Provider>
  );
}
