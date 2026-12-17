import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Check,
  Copy,
  FilePenLine,
  HelpCircle,
  PanelLeftClose,
  PanelLeftOpen,
  Settings2,
} from "lucide-react";
import {
  lazy,
  type ReactNode,
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useAppearance } from "./appearance";
import { Modal } from "./components/Modal";
import { Sidebar, viewNames } from "./components/Sidebar";
import { Chat } from "./features/chat/Chat";
import type { MessageLocation } from "./features/chat/ChatHistory";
import { ConversationExport } from "./features/chat/ConversationExport";
import { SessionUsageButton } from "./features/chat/SessionUsage";
import { LibraryActions } from "./features/library/LibraryActions";
import { Sessions } from "./features/library/Sessions";
import { DiagnosticsExport } from "./features/settings/DiagnosticsExport";
import { useAppUpdate } from "./features/settings/useAppUpdate";
import { type WorkEdit, WorkEditor, WorkLibrary } from "./features/team/WorkLibrary";
import { CloseDialog } from "./features/window/CloseDialog";
import { TitleBar, useWindowHistory } from "./features/window/TitleBar";
import { rememberUsageTour, shouldShowUsageTour, UsageTour } from "./features/window/UsageTour";
import { ConversationWorkspace, WorkspaceToggle } from "./features/workspace/ConversationWorkspace";
import type { ChatStarted, View } from "./generated/contracts";
import { tr } from "./i18n.ts";
import { IntegrationsContext, useIntegrationState } from "./state/integrations";
import { errorMessage, native, useApplication } from "./state/useApplication";

const RunOverview = lazy(() =>
  import("./features/overview/RunOverview").then(({ RunOverview }) => ({ default: RunOverview })),
);
const Settings = lazy(() =>
  import("./features/settings/Settings").then(({ Settings }) => ({ default: Settings })),
);
const narrow = () => window.matchMedia("(max-width: 650px)").matches;

export function App() {
  const application = useApplication();
  const { snapshot, error, setError, busy, mutate, refresh, accept } = application;
  useAppearance(snapshot?.theme, snapshot?.language);
  const history = useWindowHistory(snapshot);
  const integrations = useIntegrationState(application);
  const update = useAppUpdate();
  const updateHint = update.state?.installRequested
    ? tr("待确认")
    : update.state?.notify
      ? update.state.status === "ready"
        ? tr("待安装")
        : tr("有更新")
      : "";
  const [collapsed, setCollapsed] = useState(narrow);
  const [notice, setNotice] = useState("");
  const [tour, setTour] = useState(0);
  const [chatDirty, setChatDirty] = useState(false);
  const [composing, setComposing] = useState(false);
  const [sessionEditing, setSessionEditing] = useState(false);
  const [running, setRunning] = useState(false);
  const [work, setWork] = useState<WorkEdit>();
  const [launching, setLaunching] = useState("");
  const launchingRef = useRef(false);
  const [pending, setPending] = useState<(() => void) | null>(null);
  const [location, setLocation] = useState<
    (MessageLocation & { sessionId: string; request: number }) | null
  >(null);
  const navigation = useRef(0);
  const firstRun = useRef(true);
  const settings = snapshot?.settingsTab;
  const session = snapshot?.sessions.find((item) => item.id === snapshot.activeSessionId);
  const workspace = session?.id ?? snapshot?.chatDraft?.id ?? "";
  const project = session?.projectId ?? snapshot?.chatDraft?.projectId ?? "";
  const archived = !!(
    session?.archived || snapshot?.archivedProjects.some((p) => p.id === project)
  );
  const folder = [...(snapshot?.projects ?? []), ...(snapshot?.archivedProjects ?? [])].find(
    (p) => p.id === project,
  );
  const target = location?.sessionId === workspace ? location : null;
  const unsaved = useRef(false);
  const hasEdits = chatDirty || sessionEditing || !!work || integrations.modelDraft;
  unsaved.current = hasEdits;
  const closeSettings = () => {
    const close = () => void mutate({ type: "setSettingsTab", tab: null });
    if (integrations.modelDraft) leave(close);
    else close();
  };

  useLayoutEffect(() => {
    if (snapshot?.reducedMotion === undefined) return;
    const preference = window.matchMedia("(prefers-reduced-motion: reduce)");
    const syncMotion = () =>
      document.documentElement.toggleAttribute(
        "data-reduced-motion",
        snapshot.reducedMotion || preference.matches,
      );
    syncMotion();
    preference.addEventListener("change", syncMotion);
    return () => preference.removeEventListener("change", syncMotion);
  }, [snapshot?.reducedMotion]);
  useLayoutEffect(() => {
    if (native)
      void invoke("protect_navigation", {
        chat: composing || chatDirty,
        unsaved: hasEdits,
      }).catch((e) => setError(errorMessage(e)));
  }, [chatDirty, composing, hasEdits, setError]);
  useEffect(() => {
    const guard = (event: BeforeUnloadEvent) => {
      if (unsaved.current) event.preventDefault();
    };
    window.addEventListener("beforeunload", guard);
    return () => window.removeEventListener("beforeunload", guard);
  }, []);
  useLayoutEffect(() => {
    // 外部导航可以在引导期间切换页面，旧页面的遮罩不能留在新页面上。
    if (snapshot?.view) setTour(0);
  }, [snapshot?.view]);
  useEffect(() => {
    if (!native || !snapshot || !firstRun.current) return;
    firstRun.current = false;
    if (!snapshot.sessions.length && !snapshot.projects.length && shouldShowUsageTour()) setTour(1);
  }, [snapshot]);
  useEffect(() => {
    if (!native) return;
    const subscription = listen("guide-tour-requested", () => setTour((id) => id + 1));
    return () => {
      void subscription.then(
        (dispose) => dispose(),
        () => {},
      );
    };
  }, []);
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(""), 3200);
    return () => window.clearTimeout(timer);
  }, [notice]);
  useLayoutEffect(() => {
    if (settings) navigation.current++;
  }, [settings]);
  useEffect(() => {
    if (location && workspace !== location.sessionId) setLocation(null);
  }, [location, workspace]);

  function leave(action: () => void) {
    if (unsaved.current) setPending(() => action);
    else action();
  }
  function dismiss() {
    if (narrow()) setCollapsed(true);
  }
  function editWork(edit: WorkEdit) {
    setError("");
    setWork(edit);
    dismiss();
  }
  async function launchTask(sessionId: string, expectedRevision: number) {
    if (launchingRef.current) return false;
    launchingRef.current = true;
    setLaunching(sessionId);
    setError("");
    try {
      const result = await invoke<ChatStarted>("start_task", { sessionId, expectedRevision });
      accept(result.snapshot);
      if (!result.created && result.snapshot.activeSessionId !== sessionId)
        await mutate({ type: "openSession", sessionId });
      dismiss();
      return true;
    } catch (e) {
      await refresh();
      setError(errorMessage(e));
      return false;
    } finally {
      launchingRef.current = false;
      setLaunching("");
    }
  }
  function navigate(view: View, direction?: "back" | "forward") {
    leave(() => {
      navigation.current++;
      if (direction) history.go(direction);
      void mutate({ type: "navigate", view }).then((next) => {
        if (next) dismiss();
        else history.cancel();
      });
    });
  }
  function newChat(projectId: string) {
    leave(() => {
      navigation.current++;
      void mutate({ type: "newChat", projectId: projectId || null }).then((next) => {
        if (next) dismiss();
      });
    });
  }
  function openSession(
    sessionId: string,
    sequence?: number | null,
    direction?: "back" | "forward",
  ) {
    if (!snapshot) return;
    const origin = {
      view: snapshot.view,
      sessionId: snapshot.activeSessionId,
      draftId: snapshot.chatDraft?.id ?? null,
    };
    const go = async () => {
      const request = ++navigation.current;
      try {
        const before =
          typeof sequence === "number"
            ? await invoke<number | null>("history_before", { sessionId, sequence })
            : null;
        if (request !== navigation.current) return;
        if (direction) history.go(direction);
        const next = await mutate({ type: "openSession", sessionId, origin });
        if (!next || request !== navigation.current) {
          if (direction) history.cancel();
          return;
        }
        setLocation(sequence === undefined ? null : { sessionId, sequence, before, request });
        dismiss();
      } catch (e) {
        if (request === navigation.current) setError(errorMessage(e));
      }
    };
    if (snapshot.activeSessionId === sessionId && sequence === undefined) void go();
    else leave(() => void go());
  }
  async function addProject() {
    try {
      const path = await open({ directory: true, multiple: false, title: tr("选择项目文件夹") });
      if (!path) return;
      const next = await mutate({ type: "addProject", path });
      if (next?.activeProjectId) {
        const opened = await mutate({ type: "newChat", projectId: next.activeProjectId });
        if (opened) dismiss();
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  async function copySessionId(id: string) {
    try {
      await navigator.clipboard.writeText(id);
      setNotice(tr("已复制会话 ID"));
    } catch {
      setError(tr("无法写入剪贴板，请再试一次。"));
    }
  }
  function finishTour() {
    rememberUsageTour();
    setTour(0);
  }
  async function openGuide() {
    if (!native) {
      setTour((id) => id + 1);
      return;
    }
    try {
      await invoke("open_usage_guide");
      if (tour) finishTour();
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  const label = collapsed ? tr("展开侧栏") : tr("收起侧栏");
  const toggle = (
    <button
      type="button"
      className={native ? undefined : "icon-button"}
      title={label}
      aria-label={label}
      aria-expanded={!collapsed}
      aria-controls="app-navigation"
      data-guide="navigation"
      onClick={() => setCollapsed((value) => !value)}
    >
      {collapsed ? <PanelLeftOpen size={17} /> : <PanelLeftClose size={17} />}
    </button>
  );
  function header(context?: ReactNode) {
    const chat = snapshot?.view === "chat";
    const title = chat
      ? (session?.title ?? tr("新会话"))
      : snapshot
        ? viewNames[snapshot.view]
        : __APP_NAME__;
    return (
      <header className={chat ? "topbar chat-topbar" : "topbar"}>
        {!native && toggle}
        <div className="topbar-heading">
          <span className="page-location" title={title}>
            {title}
          </span>
          {context}
        </div>
        <div className="topbar-actions">
          {chat && session && (
            <>
              <SessionUsageButton key={session.id} session={session} snapshot={snapshot} />
              <button
                type="button"
                className="icon-button"
                aria-label={tr("复制会话 ID")}
                title={tr("复制会话 ID")}
                onClick={() => void copySessionId(session.id)}
              >
                <Copy size={17} />
              </button>
              <ConversationExport
                key={session.id}
                sessionId={session.id}
                projectDirectory={folder?.path}
              />
            </>
          )}
          <button
            type="button"
            className="icon-button usage-guide-trigger"
            aria-label={tr("使用指南")}
            title={tr("使用指南")}
            onClick={() => void openGuide()}
          >
            <HelpCircle size={17} />
          </button>
          {chat && <WorkspaceToggle />}
        </div>
      </header>
    );
  }
  function chooseProject() {
    const choice = document.getElementById("chat-project-picker");
    choice?.focus();
    choice?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
  }
  return (
    <LibraryActions
      apply={mutate}
      copySessionId={copySessionId}
      busy={busy}
      error={error}
      onError={setError}
    >
      <IntegrationsContext value={integrations}>
        <TitleBar
          sidebarToggle={toggle}
          canBack={!!history.back && !busy}
          canForward={!!history.forward && !busy}
          ready={!!snapshot || !!error}
          onError={setError}
          go={(direction) => {
            const page = history[direction];
            if (!page || busy) return;
            if (page.session) openSession(page.session, undefined, direction);
            else navigate(page.view, direction);
          }}
        />
        <div
          className={`app-shell ${native ? "desktop-shell " : ""}${collapsed ? "sidebar-collapsed" : ""}`}
        >
          <Sidebar
            snapshot={snapshot}
            busy={busy}
            onCollapse={native ? undefined : () => setCollapsed(true)}
            onNavigate={navigate}
            onNewChat={newChat}
            onAddProject={() => leave(() => void addProject())}
            onNewTask={() => editWork({ type: "task" })}
            onOpenSession={openSession}
            updateHint={updateHint}
            onSettings={() =>
              void mutate({ type: "setSettingsTab", tab: updateHint ? "appearance" : "models" })
            }
          />
          <main className="main">
            {snapshot?.view !== "chat" && header()}
            {error && (
              <div className="inline-message library-error" role="alert">
                {error}
              </div>
            )}
            {native && !snapshot && error && (
              <div className="library-error">
                <DiagnosticsExport />
              </div>
            )}
            {snapshot && (
              <>
                <ConversationWorkspace
                  key={workspace}
                  snapshot={snapshot}
                  openSession={openSession}
                  session={workspace}
                  project={project}
                  projectPath={folder?.path ?? ""}
                  onError={setError}
                  building={running}
                  visible={snapshot.view === "chat"}
                  tools={snapshot.desktopTools}
                  archived={archived}
                  chooseProject={archived ? undefined : chooseProject}
                >
                  <Chat
                    key={`${workspace}/${target?.request ?? ""}`}
                    openSession={openSession}
                    location={target}
                    snapshot={snapshot}
                    mutate={mutate}
                    editTask={(task, draft) => editWork({ type: "task", task, ...draft })}
                    launchTask={launchTask}
                    launching={!!launching}
                    refresh={refresh}
                    onError={setError}
                    renderHeader={header}
                    onDirty={setChatDirty}
                    onComposing={setComposing}
                    onRunning={setRunning}
                  />
                </ConversationWorkspace>
                {snapshot.view === "overview" && (
                  <Suspense fallback={<p role="status">{tr("正在打开运行概览…")}</p>}>
                    <RunOverview />
                  </Suspense>
                )}
                {(snapshot.view === "tasks" || snapshot.view === "teams") && (
                  <WorkLibrary
                    key={snapshot.view}
                    snapshot={snapshot}
                    edit={editWork}
                    open={openSession}
                    launch={launchTask}
                    busy={busy || !!launching}
                    mutate={mutate}
                    onError={setError}
                  />
                )}
                <div hidden={snapshot.view !== "sessions"}>
                  <Sessions
                    snapshot={snapshot}
                    busy={busy}
                    apply={mutate}
                    onOpen={openSession}
                    onEditing={setSessionEditing}
                    onError={setError}
                  />
                </div>
              </>
            )}
          </main>
          {collapsed || (
            <button
              type="button"
              className="sidebar-scrim"
              aria-label={tr("收起侧栏")}
              onClick={() => setCollapsed(true)}
            />
          )}
          <div className={`toast ${notice ? "visible" : ""}`} role="status" aria-live="polite">
            {notice && (
              <>
                <Check size={16} />
                {notice}
              </>
            )}
          </div>
          {pending && (
            <Modal
              title={tr("放弃尚未保存的修改？")}
              icon={FilePenLine}
              tone="warning"
              onClose={() => setPending(null)}
            >
              <p className="dialog-body">{tr("离开此处会丢失尚未保存的修改。")}</p>
              <footer className="modal-actions">
                <button
                  type="button"
                  className="secondary destructive"
                  onClick={() => {
                    setPending(null);
                    pending();
                  }}
                >
                  {tr("放弃修改并继续")}
                </button>
                <button type="button" className="primary" onClick={() => setPending(null)}>
                  {tr("留在此处")}
                </button>
              </footer>
            </Modal>
          )}
          {work && snapshot && (
            <WorkEditor
              edit={work}
              snapshot={snapshot}
              busy={busy || !!launching}
              error={error}
              mutate={mutate}
              launch={launchTask}
              close={() => {
                setWork(undefined);
                setError("");
              }}
            />
          )}
          {settings && snapshot && (
            <Suspense
              fallback={
                <Modal title={tr("设置")} icon={Settings2} onClose={closeSettings}>
                  <p className="dialog-body" role="status">
                    {tr("正在打开设置…")}
                  </p>
                </Modal>
              }
            >
              <Settings
                tab={settings}
                onTab={(tab) => void mutate({ type: "setSettingsTab", tab })}
                search={snapshot.search}
                revision={snapshot.revision}
                accept={accept}
                theme={snapshot.theme}
                language={snapshot.language}
                onLanguage={(language) => void mutate({ type: "setLanguage", language })}
                reducedMotion={snapshot.reducedMotion}
                onReducedMotion={(enabled) => void mutate({ type: "setReducedMotion", enabled })}
                closeBehavior={snapshot.windowCloseBehavior}
                onCloseBehavior={(behavior) =>
                  void mutate({ type: "setWindowCloseBehavior", behavior })
                }
                desktopTools={snapshot.desktopTools}
                onDesktopTools={(settings) => void mutate({ type: "setDesktopTools", settings })}
                runLimit={snapshot.maxConcurrentRuns}
                onRunLimit={async (limit) =>
                  !!(await mutate({ type: "setMaxConcurrentRuns", limit }))
                }
                busy={busy}
                error={error}
                onClose={closeSettings}
                update={update}
                unsaved={hasEdits}
                onTheme={(theme) => void mutate({ type: "setTheme", theme })}
              />
            </Suspense>
          )}
          <CloseDialog
            unsaved={unsaved}
            behavior={snapshot?.windowCloseBehavior ?? "ask"}
            onError={setError}
          />
          {tour > 0 && snapshot && (
            <UsageTour
              key={tour}
              reducedMotion={snapshot.reducedMotion}
              onClose={finishTour}
              onGuide={() => void openGuide()}
            />
          )}
        </div>
      </IntegrationsContext>
    </LibraryActions>
  );
}
