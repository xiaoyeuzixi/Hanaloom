import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import {
  ArrowUp,
  CornerDownLeft,
  Folder,
  ListPlus,
  Network,
  RotateCcw,
  Settings2,
  ShieldCheck,
  Square,
} from "lucide-react";
import { Fragment, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import brandIcon from "../../../icon.png";
import { AgentIcon } from "../../components/AgentIcon";
import { CompactSelect } from "../../components/CompactSelect";
import { appendQuote, QuoteParagraph } from "../../components/WebPageReader";
import type {
  ChatEntry,
  ChatPage,
  ChatRun,
  Command,
  Member,
  QueuedMessage,
  QueueEdit,
  Session,
  Snapshot,
  WorkTask,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { useIntegrations } from "../../state/integrations";
import { readDraft, writeDraft } from "../../state/localDraft";
import { memberModel, selectableEfforts } from "../../state/modelPresets";
import { errorMessage, native } from "../../state/useApplication";
import { createMember, MemberEditor } from "../team/MemberEditor";
import { ModelPicker } from "../team/ModelPicker";
import { selectRuntime } from "../team/modelChoices";
import {
  permissionAvailable,
  permissionHelp,
  permissionLabels,
  permissionModes,
} from "../team/permissions";
import { ReasoningField } from "../team/ReasoningField";
import {
  approvedPlan,
  discussionProgress,
  isActive,
  productionDraft,
  taskModes,
  teamLabel,
} from "../team/taskModes";
import type { TaskDraft } from "../team/WorkLibrary";
import { TurnCard } from "../workspace/TurnChanges";
import { AgentReply } from "./AgentReply";
import { AgentRuns, RunButton, TeamStage } from "./AgentRuns";
import { ChatHistory, type MessageLocation } from "./ChatHistory";
import { SentImages } from "./ChatImages";
import { useDictation } from "./Dictation";
import { DiscussionBar } from "./DiscussionBar";
import { MemberDetails } from "./MemberDetails";
import {
  AttachmentTray,
  MessageAttachments,
  messageLimit,
  useAttachments,
} from "./MessageAttachments";
import { MessageQueue } from "./MessageQueue";
import { TaskLink } from "./TaskActivity";
import { TaskDetails } from "./TaskDetails";
import "./chat.css";

const emptyPage: ChatPage = { entries: [], runs: [], peers: [], activeRun: null, nextCursor: null };
const statusNames: Record<ChatRun["status"], string> = {
  get running() {
    return tr("正在运行");
  },
  get cancelling() {
    return tr("正在停止");
  },
  get completed() {
    return tr("已完成");
  },
  get cancelled() {
    return tr("已停止");
  },
  get paused() {
    return tr("讨论已暂停");
  },
  get failed() {
    return tr("未完成");
  },
  get interrupted() {
    return tr("已中断");
  },
};

function UserText({ text }: { text: string }) {
  if (text.length <= 480) return <div className="chat-message-text">{text}</div>;
  return (
    <details className="chat-message-text long-request">
      <summary data-more={tr("展开全文")} data-less={tr("收起全文")}>
        <span>{text}</span>
      </summary>
      {text}
    </details>
  );
}

export function Chat({
  openSession,
  location,
  snapshot,
  refresh,
  onError,
  renderHeader,
  onDirty,
  onComposing,
  mutate,
  onRunning,
  editTask,
  launchTask,
  launching,
}: {
  openSession: (id: string) => void;
  location: MessageLocation | null;
  snapshot: Snapshot;
  refresh: () => Promise<unknown>;
  onError: (message: string) => void;
  renderHeader: (context: ReactNode) => ReactNode;
  onDirty: (dirty: boolean) => void;
  onComposing: (active: boolean) => void;
  mutate: (command: Command) => Promise<Snapshot | null>;
  onRunning: (running: boolean) => void;
  editTask: (task: WorkTask, draft?: TaskDraft) => void;
  launchTask: (id: string, revision: number) => Promise<boolean>;
  launching: boolean;
}) {
  const {
    startChat,
    initialAgent,
    runtimeName,
    selectableRuntimes: runtimes,
    disabledRuntimes,
    providers,
    inventory,
    write,
    operations,
    presetMatches,
    working,
  } = useIntegrations();
  const persisted = snapshot.sessions.find((s) => s.id === snapshot.activeSessionId);
  const draftKey = persisted
    ? `session.${persisted.id}`
    : `new.${snapshot.chatDraft?.projectId ?? ""}`;
  const files = useAttachments(`${draftKey}.files`, true);
  const previousKey = useRef(draftKey);
  const [restored] = useState(() =>
    readDraft<{
      text: string;
      original: Member[];
      members: Member[];
    }>(draftKey),
  );
  const [initialSession, setInitialSession] = useState<Session>(
    () =>
      persisted ?? {
        id: snapshot.chatDraft?.id ?? crypto.randomUUID(),
        title: tr("新会话"),
        projectId: snapshot.chatDraft?.projectId ?? "",
        members: restored?.original ?? [{ ...createMember("助手"), ...initialAgent }],
        archived: false,
      },
  );
  const [memberEdit, setMemberEdit] = useState<{ original: Member[]; members: Member[] } | null>(
    restored && JSON.stringify(restored.original) !== JSON.stringify(restored.members)
      ? { original: restored.original, members: restored.members }
      : null,
  );
  // 首屏目录异步返回时只填充空白草稿，不能覆盖已选的 Agent、模型或恢复的会话。
  useEffect(() => {
    const first = initialSession.members[0];
    if (!persisted && !restored && !memberEdit && first && !first.runtime && initialAgent.runtime) {
      setInitialSession({ ...initialSession, members: [{ ...first, ...initialAgent }] });
    }
  }, [initialAgent, initialSession, memberEdit, persisted, restored]);
  const source = persisted ?? initialSession;
  // 项目归属单独提交，模型和提示词仍可在发送前编辑。
  const projectId = persisted?.projectId ?? snapshot.chatDraft?.projectId ?? "";
  const archivedProject = snapshot.archivedProjects.find((p) => p.id === projectId);
  const session = {
    ...source,
    projectId,
    archived: source.archived || !!archivedProject,
    members: memberEdit?.members ?? source.members,
  };
  const [text, setText] = useState(restored?.text ?? "");
  const [page, setPage] = useState<ChatPage>(emptyPage);
  const [detail, setDetail] = useState<ChatRun | null>(null);
  const [watching, watch] = useState<string>();
  const replayRun = useRef<string | undefined>(undefined);
  const [pageReady, setPageReady] = useState(false);
  const [earlier, setEarlier] = useState<ChatPage | null>(null);
  const [focus, setFocus] = useState(location);
  const boundary = focus?.before ?? null;
  const historyRequest = useRef(0);
  const [loading, setLoading] = useState(false);
  const [sendState, setSendState] = useState<"idle" | "message" | "retry">("idle");
  const sending = sendState !== "idle";
  const [producing, setProducing] = useState(false);
  const [editing, setEditing] = useState(false);
  const [openingProject, setOpeningProject] = useState(false);
  const pending = useRef(false);
  const request = useRef<{ signature: string; id: string } | null>(null);
  const reload = useRef<() => Promise<void>>(async () => {});
  const alive = useRef(true);
  const nearBottom = useRef(true);
  const composer = useRef<HTMLTextAreaElement>(null);
  const member = session.members[0] ?? createMember("助手");
  const task = snapshot.tasks.find((t) => t.sessionId === session.id);
  const discussion = !!task && taskModes[task.mode].readOnly;
  const latest = page.runs.at(-1);
  const pendingTask =
    task && !page.runs.length && !page.nextCursor && boundary === null ? task : undefined;
  const visible = snapshot.view === "chat";
  const voice = useDictation(
    composer,
    draftKey,
    visible &&
      !snapshot.settingsTab &&
      !session.archived &&
      !sending &&
      !pendingTask &&
      !editing &&
      !openingProject &&
      !producing,
    setText,
    onError,
  );
  const peers = useMemo(() => {
    const groups = new Map<string, Map<string, ChatRun>>();
    for (const run of [...(earlier?.peers ?? []), ...page.peers]) {
      if (!run.peer) continue;
      const entries = groups.get(run.peer.rootRun) ?? new Map<string, ChatRun>();
      entries.set(run.id, run);
      groups.set(run.peer.rootRun, entries);
    }
    return groups;
  }, [earlier?.peers, page.peers]);
  const latestPeers = useMemo(
    () => Array.from(peers.get(latest?.id ?? "")?.values() ?? []),
    [latest, peers],
  );
  const progress = useMemo(
    () => (task && discussion && latest ? discussionProgress(task, latest, latestPeers) : null),
    [task, discussion, latest, latestPeers],
  );
  const team = !!task && task.mode !== "single" && !!latest;
  const hosted = team && !!task.hostId;
  const running = page.activeRun !== null || (team && latestPeers.some(isActive));
  useEffect(() => onRunning(running), [onRunning, running]);
  const settingsLocked =
    running ||
    sending ||
    producing ||
    openingProject ||
    session.archived ||
    !!pendingTask ||
    voice.active;
  const feedbackOpen =
    team && (latest.status === "running" || latestPeers.some((r) => r.status === "running"));
  const queued = page.queued ?? [];
  const firstQueued = feedbackOpen ? queued.find((item) => item.root === latest.id) : undefined;
  const insertFirst = firstQueued && !text.trim() && !files.items.length;
  const sendLabel = !team
    ? tr("发送消息")
    : feedbackOpen
      ? insertFirst
        ? tr("立即插入")
        : tr("加入队列")
      : hosted
        ? tr("只发给主持人")
        : task.mode === "brainstorm"
          ? tr("继续构思")
          : discussion
            ? tr("继续讨论")
            : tr("交给原团队继续修改");
  const linkedTasks = useMemo(() => {
    const linked = new Map<string, WorkTask[]>();
    for (const item of snapshot.tasks) {
      if (!item.source) continue;
      const { runId } = item.source;
      const tasks = linked.get(runId) ?? [];
      tasks.push(item);
      linked.set(runId, tasks);
    }
    return linked;
  }, [snapshot.tasks]);
  const production = useMemo(() => {
    const proposal = approvedPlan(page.plan, progress);
    if (
      task?.mode !== "discussThenBuild" ||
      !latest ||
      !persisted ||
      !proposal ||
      session.archived ||
      boundary !== null ||
      sending ||
      linkedTasks.has(latest.id)
    )
      return;
    return {
      draft: productionDraft(persisted, task, latest.id, proposal),
      count: task.startMembers.length,
    };
  }, [
    task,
    latest,
    persisted,
    progress,
    session.archived,
    boundary,
    sending,
    linkedTasks,
    page.plan,
  ]);
  const { modelId, provider, entry, preset } = memberModel(
    member,
    providers,
    inventory.profiles,
    presetMatches,
    snapshot.presetCatalog?.presets,
  );
  const missingService = !!member.model && !provider;
  const dirty = text.length > 0 || memberEdit !== null;
  const conflict =
    memberEdit !== null && JSON.stringify(memberEdit.original) !== JSON.stringify(source.members);
  const installing = operations.some((o) => o.runtimeId === member.runtime && !o.finished);
  const runtimeEntry = runtimes.find((r) => r.id === member.runtime);
  const setting = snapshot.modelSettings.find(
    (s) => s.providerId === member.model?.providerId && s.modelId === member.model?.modelId,
  );
  const modelImages = setting?.imageInput ?? entry?.capabilities.imageInput ?? preset?.imageInput;
  const imageIssue = !runtimeEntry?.chatImages
    ? tr("当前 Agent 暂不支持传图")
    : modelImages === false
      ? tr("当前模型仅支持文本")
      : "";
  const hasImages = files.imageIds.length > 0;
  const runnable = !!runtimeEntry;
  const permissionSupported = permissionAvailable(runtimeEntry, member.permission, !!projectId);
  const toolDisabled = disabledRuntimes.includes(member.runtime) || !member.runtime;
  const efforts = selectableEfforts(
    runtimeEntry?.reasoningEfforts ?? [],
    entry?.capabilities.reasoningEfforts,
    preset?.efforts,
  );
  const invalidReasoning = !efforts.includes(member.reasoning);
  const canStart =
    native &&
    !settingsLocked &&
    !files.reading &&
    runnable &&
    permissionSupported &&
    !toolDisabled &&
    !installing &&
    !!runtimeEntry?.runnable &&
    !!modelId &&
    !missingService &&
    !invalidReasoning &&
    !conflict;
  const canSend =
    (!task || pageReady) &&
    !voice.active &&
    (feedbackOpen
      ? !sending && !producing && !session.archived && !files.reading && !hasImages
      : canStart && (!hasImages || !imageIssue)) &&
    !!(text.trim() || files.items.length);
  const retryAvailable =
    !task &&
    latest &&
    !latest.reviewPause &&
    ["failed", "interrupted", "cancelled"].includes(latest.status) &&
    latest.sessionId === session.id &&
    latest.projectId === projectId &&
    !session.archived &&
    !page.entries.some((e) => e.runId === latest.id && e.external);
  const retryRoot =
    task &&
    latest &&
    boundary === null &&
    !session.archived &&
    latest.projectId === projectId &&
    !running
      ? latest.id
      : undefined;
  const retryTask = useCallback(async () => {
    if (!persisted || !retryRoot || pending.current) return;
    pending.current = true;
    setSendState("retry");
    onError("");
    // 只引用当前会话。未提交的成员设置、正文、图片和待发队列不随重试发送。
    const signature = `retry:${retryRoot}:${snapshot.revision}`;
    if (request.current?.signature !== signature)
      request.current = { signature, id: crypto.randomUUID() };
    try {
      await startChat({
        session: persisted,
        retryOf: retryRoot,
        requestId: request.current.id,
        expectedRevision: snapshot.revision,
        text: "",
        imageIds: [],
      });
      request.current = null;
      nearBottom.current = true;
    } catch (error) {
      await refresh();
      onError(errorMessage(error));
    } finally {
      await reload.current();
      pending.current = false;
      setSendState("idle");
    }
  }, [onError, persisted, refresh, retryRoot, snapshot.revision, startChat]);
  const retryDisabled = !native || settingsLocked || files.reading || launching;
  const { turns, runsById } = useMemo(() => {
    const runs = [...(earlier?.runs ?? []), ...(boundary === null ? page.runs : [])];
    const entries = [...(earlier?.entries ?? []), ...(boundary === null ? page.entries : [])];
    const seen = new Set<number>();
    // 同一回合可能跨页，按序号去重后沿用同一张回复卡。
    const turns = new Map<string, { input?: ChatEntry; replies: ChatEntry[] }>();
    for (const entry of entries) {
      if (seen.has(entry.sequence)) continue;
      seen.add(entry.sequence);
      const turn = turns.get(entry.runId) ?? { replies: [] };
      if (entry.role === "assistant") turn.replies.push(entry);
      else turn.input = entry;
      turns.set(entry.runId, turn);
    }
    return { turns, runsById: new Map(runs.map((run) => [run.id, run])) };
  }, [boundary, earlier, page.entries, page.runs]);
  const shownRun = watching
    ? (runsById.get(watching) ?? page.runs.find((r) => r.id === watching))
    : undefined;
  const shownPeers = watching ? Array.from(peers.get(watching)?.values() ?? []) : [];
  const stage = useMemo(() => {
    for (let i = page.runs.length - 1; i >= 0; i--) {
      const run = page.runs[i];
      if (run && peers.has(run.id)) return run;
    }
  }, [page.runs, peers]);
  const stageActive = useCallback(
    (run: ChatRun) => isActive(run) || Array.from(peers.get(run.id)?.values() ?? []).some(isActive),
    [peers],
  );
  const stageLive = stage && stageActive(stage);
  const openStage = useCallback(
    (run: ChatRun) => {
      replayRun.current = stageActive(run) ? undefined : run.id;
      watch(run.id);
    },
    [stageActive],
  );

  async function confirmProduction() {
    if (!production || pending.current || launching || settingsLocked) return;
    pending.current = true;
    setProducing(true);
    onError("");
    try {
      const saved = await mutate(production.draft);
      if (saved) await launchTask(production.draft.session.id, saved.revision);
    } finally {
      pending.current = false;
      setProducing(false);
    }
  }

  // 草稿自动保存后仍可能正在输入。仅保护外部导航，用户自己切换会话仍沿用草稿恢复。
  const composing = dirty || editing || files.items.length > 0 || files.reading || voice.active;
  useEffect(() => {
    onComposing(composing);
    return () => onComposing(false);
  }, [composing, onComposing]);
  useEffect(() => {
    const stored = writeDraft(
      draftKey,
      dirty
        ? {
            text,
            original: memberEdit?.original ?? source.members,
            members: memberEdit?.members ?? source.members,
          }
        : null,
    );
    onDirty((dirty && !stored) || editing);
    if (previousKey.current !== draftKey && stored) {
      writeDraft(previousKey.current, null);
      previousKey.current = draftKey;
    }
    return () => onDirty(false);
  }, [dirty, editing, onDirty, draftKey, text, memberEdit, source.members]);
  useEffect(() => {
    if (boundary === null) return;
    let active = true;
    void invoke<ChatPage>("chat_page", { sessionId: session.id, before: boundary })
      .then((result) => {
        if (active) setEarlier(result);
      })
      .catch((e) => {
        if (active) onError(errorMessage(e));
      });
    return () => {
      active = false;
    };
  }, [boundary, session.id, onError]);
  useEffect(() => {
    alive.current = true;
    if (!native || !visible) return;
    const reads = watchChanges({
      subscribe: chatChanges(session.id),
      read: () => invoke<ChatPage>("chat_page", { sessionId: session.id, before: null }),
      update: (page) => {
        setPage(page);
        setPageReady(true);
        return (
          page.activeRun !== null ||
          page.peers.some((p) => p.status === "running" || p.status === "cancelling")
        );
      },
      onError: (error) => {
        onError(errorMessage(error));
        setPageReady(true);
      },
    });
    reload.current = reads.refresh;
    return () => {
      alive.current = false;
      reads.dispose();
    };
  }, [session.id, visible, onError]);
  function updateMember(value: Member) {
    const original = memberEdit?.original ?? source.members;
    const members = session.members.map((m) => (m.id === value.id ? value : m));
    setMemberEdit(
      JSON.stringify(members) === JSON.stringify(original) ? null : { original, members },
    );
  }

  async function chooseProject(id: string) {
    if (openingProject || pending.current || files.reading) return;
    setOpeningProject(true);
    try {
      let target = id;
      if (id === "__open__") {
        const path = await open({ directory: true, multiple: false, title: tr("打开项目文件夹") });
        if (!path) return;
        const next = await mutate({ type: "addProject", path });
        if (!next?.activeProjectId || !alive.current) return;
        target = next.activeProjectId;
      }
      if (target === projectId) return;
      if (!persisted && (readDraft(`new.${target}`) || readDraft(`new.${target}.files`))) {
        // 每个项目保留自己的草稿。切换前先检查正文、设置和附件是否已有内容。
        if (dirty || files.items.length) {
          onError(tr("目标项目已有会话草稿。当前输入和附件已保留，可从侧栏新建会话打开目标草稿。"));
          return;
        }
        await mutate({ type: "newChat", projectId: target || null });
        return;
      }
      await mutate({ type: "setSessionProject", sessionId: session.id, projectId: target });
    } catch (e) {
      onError(errorMessage(e));
    } finally {
      setOpeningProject(false);
    }
  }

  function editQueue(edit: Omit<QueueEdit, "sessionId">) {
    return invoke<boolean>("edit_message_queue", { edit: { ...edit, sessionId: session.id } });
  }

  async function queuedAction(item: QueuedMessage, action: "insert" | "send" | "remove") {
    if (pending.current || voice.active || (action !== "remove" && session.archived)) return;
    pending.current = true;
    setSendState("message");
    onError("");
    try {
      await editQueue({ action, root: item.root, requestId: item.requestId, text: "" });
      if (action !== "remove") returnToLatest();
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      await reload.current();
      pending.current = false;
      setSendState("idle");
      requestAnimationFrame(() => composer.current?.focus());
    }
  }

  async function send(retry?: ChatRun, immediate = false) {
    if (!retry && immediate && insertFirst) return queuedAction(firstQueued, "insert");
    if (pending.current || (retry ? !canStart || !retryAvailable : !canSend)) return;
    // 重试从已保存的回合恢复原文和附件，不读取或清空正在编辑的草稿。
    const body = retry ? "" : files.body(text);
    const imageIds = retry ? [] : files.imageIds;
    if (!retry && !body && !hasImages) return;
    if ([...body].length > messageLimit) {
      onError(tr("正文与附件合计超过 20,000 字。"));
      return;
    }
    const next = {
      ...session,
      title: persisted
        ? session.title
        : (text.trim() || files.items[0]?.name || tr("新会话")).slice(0, 60),
    };
    const signature = JSON.stringify([
      next,
      body,
      imageIds,
      retry?.id,
      feedbackOpen && latest?.id,
      immediate,
    ]);
    if (request.current?.signature !== signature)
      request.current = { signature, id: crypto.randomUUID() };
    pending.current = true;
    setSendState("message");
    onError("");
    const requestId = request.current.id;
    const sendTurn = () =>
      startChat({
        requestId,
        expectedRevision: snapshot.revision,
        session: next,
        text: body,
        imageIds,
        retryOf: retry?.id,
      });
    try {
      if (feedbackOpen && latest && !immediate) {
        await editQueue({ action: "enqueue", requestId, root: latest.id, text: body });
      } else if (feedbackOpen && latest) {
        try {
          await invoke("discussion_feedback", {
            requestId,
            sessionId: session.id,
            root: latest.id,
            text: body,
          });
        } catch (error) {
          // 最后一位成员可能恰好在按下发送后交付。只接续同一次正常结束的任务。
          if ((error as { code?: string } | null)?.code !== "discussion_closing") throw error;
          const fresh = await invoke<ChatPage>("chat_page", { sessionId: session.id });
          const last = fresh.runs.at(-1);
          if (
            last?.id !== latest.id ||
            last.status !== "completed" ||
            fresh.peers.some((r) => r.peer?.rootRun === last.id && r.status !== "completed")
          )
            throw error;
          await sendTurn();
        }
      } else {
        await sendTurn();
      }
      if (!retry) {
        setText("");
        files.update([]);
        writeDraft(draftKey, null);
      }
      setMemberEdit(null);
      request.current = null;
      if (!feedbackOpen || immediate) returnToLatest();
      await reload.current();
    } catch (e) {
      await refresh();
      onError(errorMessage(e));
      await reload.current();
    } finally {
      pending.current = false;
      setSendState("idle");
      if (feedbackOpen) requestAnimationFrame(() => composer.current?.focus());
    }
  }

  function returnToLatest() {
    historyRequest.current++;
    setFocus(null);
    setEarlier(null);
    setLoading(false);
    nearBottom.current = true;
  }
  async function older() {
    const before = earlier ? earlier.nextCursor : page.nextCursor;
    if (!before) return;
    const request = ++historyRequest.current;
    setLoading(true);
    try {
      const result = await invoke<ChatPage>("chat_page", { sessionId: session.id, before });
      if (!alive.current || request !== historyRequest.current) return;
      nearBottom.current = false;
      setEarlier((old) => ({
        ...result,
        supplements: { ...result.supplements, ...old?.supplements },
        entries: [...result.entries, ...(old?.entries ?? [])],
        runs: [...result.runs, ...(old?.runs ?? [])],
        peers: [...result.peers, ...(old?.peers ?? [])],
      }));
    } catch (e) {
      onError(errorMessage(e));
    } finally {
      if (request === historyRequest.current) setLoading(false);
    }
  }

  // 编辑草稿时复用已经呈现的消息。翻页、协作进度和历史定位变化仍会立即更新。
  const cancelDictation = voice.cancel;
  const quote = useCallback(
    (tag: string) => {
      cancelDictation();
      setText((draft) => appendQuote(draft, tag));
      requestAnimationFrame(() => composer.current?.focus());
    },
    [cancelDictation],
  );
  const messages = useMemo(
    () =>
      Array.from(turns, ([runId, { input, replies }]) => {
        const run = runsById.get(runId);
        const active = boundary === null && runId === page.activeRun?.id;
        const collaborators = peers.get(runId);
        const results = task
          ? Array.from(
              new Map(
                Array.from(collaborators?.values() ?? []).map((r) => [r.sessionId, r]),
              ).values(),
            )
          : [];
        const taskTurn =
          task &&
          run &&
          (run.teamContinuation ||
            runId === task.sessionId ||
            task.mode === "single" ||
            discussion ||
            results.length > 0);
        const supplements = page.supplements?.[runId] ?? earlier?.supplements?.[runId];
        const showHistoryHit = replies.some((r) => r.sequence === focus?.sequence);
        return (
          <Fragment key={runId}>
            {input && (
              <article className="chat-message user" data-history-sequence={input.sequence}>
                {task && runId === task.sessionId && (
                  <span className="message-origin">
                    {taskModes[task.mode].label} · {teamLabel(task)}
                  </span>
                )}
                {team && runId !== task.sessionId && (run?.teamContinuation || discussion) && (
                  <span className="message-origin">
                    {hosted && run?.teamContinuation
                      ? tr("仅主持人")
                      : task.mode === "brainstorm"
                        ? tr("继续独立构思")
                        : discussion
                          ? tr("继续讨论 · 原团队")
                          : tr("继续修改 · 原团队")}
                  </span>
                )}
                {run?.retryOf && <span className="message-origin">{tr("重试")}</span>}
                {input.external ? (
                  <span className="message-origin">{tr("外部 MCP")}</span>
                ) : (
                  <span className="sr-only">{tr("你")}</span>
                )}
                {run && <SentImages runId={runId} images={run.images} />}
                {input.text && <UserText text={input.text} />}
              </article>
            )}
            {supplements?.map((note) => (
              <article className="chat-message user" key={note.sequence}>
                <span className="message-origin">
                  {tr("补充 · {0}", note.hostOnly ? tr("仅主持人") : tr("全体成员"))}
                </span>
                <UserText text={note.text} />
              </article>
            ))}
            {task &&
              task.mode !== "brainstorm" &&
              run &&
              results.length > 0 &&
              (active || results.some(isActive)) && (
                <TeamStage
                  covered={!!shownRun}
                  root={run}
                  peers={results}
                  open={() => openStage(run)}
                />
              )}
            {taskTurn && (
              <TaskDetails
                task={task}
                root={runId}
                plan={latest?.id === runId ? page.plan : undefined}
                retry={
                  runId === retryRoot
                    ? { start: retryTask, disabled: retryDisabled, pending: sendState === "retry" }
                    : undefined
                }
                members={[run, ...results].map((r) => ({
                  runId: r.id,
                  memberId: r.member.id,
                  name: r.member.name,
                  runtime: r.member.runtime,
                  status: r.status,
                  wakeCount: r.wakeCount,
                  message: r.message,
                }))}
              />
            )}
            {(!taskTurn || showHistoryHit) && (run || replies.length > 0 || active) && (
              <AgentReply
                run={run}
                entries={replies}
                inspect={setDetail}
                active={active}
                latest={latest?.id === runId}
              >
                {run && (
                  <RunButton
                    root={run}
                    peers={Array.from(collaborators?.values() ?? [])}
                    open={() => watch(run.id)}
                  />
                )}
              </AgentReply>
            )}
            {linkedTasks.get(runId)?.map((item) => (
              <TaskLink key={item.sessionId} task={item} snapshot={snapshot} open={openSession} />
            ))}
            <TurnCard run={runId} />
          </Fragment>
        );
      }),
    [
      turns,
      runsById,
      boundary,
      page.activeRun?.id,
      page.plan,
      page.supplements,
      earlier?.supplements,
      peers,
      task,
      team,
      hosted,
      discussion,
      focus?.sequence,
      shownRun,
      openStage,
      latest?.id,
      retryRoot,
      retryTask,
      retryDisabled,
      sendState,
      linkedTasks,
      snapshot,
      openSession,
    ],
  );
  return (
    <QuoteParagraph.Provider value={session.archived || sending ? null : quote}>
      {renderHeader(
        <div className="chat-context-controls">
          {stage && (
            <button
              type="button"
              className="chat-stage-link"
              aria-haspopup="dialog"
              aria-label={stageLive ? tr("协作现场") : tr("协作回放")}
              title={stageLive ? tr("打开协作现场") : tr("回放团队协作过程")}
              onClick={() => openStage(stage)}
            >
              <Network size={15} aria-hidden="true" />
              <span>{stageLive ? tr("协作现场") : tr("协作回放")}</span>
            </button>
          )}
          <div className="chat-project">
            <Folder size={15} aria-hidden="true" />
            <CompactSelect
              label={
                archivedProject?.name ??
                snapshot.projects.find((p) => p.id === session.projectId)?.name ??
                tr("不使用项目")
              }
              id="chat-project-picker"
              aria-label={tr("会话工作项目")}
              value={session.projectId}
              disabled={settingsLocked || files.reading}
              onValueChange={(value) => void chooseProject(value)}
            >
              <option value="">{tr("不使用项目")}</option>
              {snapshot.projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
              <option value="__open__">{tr("打开项目文件夹…")}</option>
            </CompactSelect>
          </div>
          <div className="permission-control">
            <ShieldCheck size={15} aria-hidden="true" />
            <CompactSelect
              label={permissionLabels[member.permission]}
              title={
                member.permission === "workspace" && !projectId
                  ? tr(
                      "单聊使用临时目录。Agent 创建任务时会在用户目录的 Hanaloom/Projects 下新建项目。",
                    )
                  : permissionHelp[member.permission]
              }
              className="chat-permission"
              aria-label={tr("Agent 文件权限")}
              value={member.permission}
              disabled={settingsLocked || discussion}
              onValueChange={(value) => {
                const permission = permissionModes.find((mode) => mode === value);
                if (permission) updateMember({ ...member, permission });
              }}
            >
              {permissionModes.map((mode) => {
                const available = permissionAvailable(runtimeEntry, mode, !!projectId);
                return (
                  <option key={mode} value={mode} disabled={!available}>
                    {permissionLabels[mode]}
                    {available ? "" : tr(" · 工具暂不支持")}
                  </option>
                );
              })}
            </CompactSelect>
          </div>
        </div>,
      )}
      <section
        className={`chat-page ${turns.size === 0 ? "chat-empty" : ""}`}
        aria-label={tr("Agent 会话")}
      >
        <ChatHistory
          follow={nearBottom}
          location={focus}
          returnToLatestPage={boundary === null ? undefined : returnToLatest}
        >
          {(earlier ? earlier.nextCursor : boundary === null && page.nextCursor) && (
            <button
              type="button"
              className="text-button history-more"
              disabled={loading}
              onClick={() => void older()}
            >
              {loading ? tr("正在读取…") : tr("查看更早的消息")}
            </button>
          )}
          {turns.size === 0 && boundary === null && persisted && !pageReady && (
            <p className="field-hint" role="status">
              {tr("正在读取会话…")}
            </p>
          )}
          {pendingTask && pageReady && (
            <div className="pending-work">
              <small>
                {tr("待启动 ·")} {taskModes[pendingTask.mode].label} · {teamLabel(pendingTask)}{" "}
                {tr("· 已选")} {pendingTask.startMembers.length} /{" "}
                {pendingTask.collaborators.length + 1} {tr("人")}
              </small>
              <h1>{session.title}</h1>
              <p>{pendingTask.goal}</p>
              <div className="pending-members">
                {[member, ...pendingTask.collaborators]
                  .filter((m) => pendingTask.startMembers.includes(m.id))
                  .map((m) => (
                    <span key={m.id}>
                      <AgentIcon runtime={m.runtime} />
                      {runtimeName(m.runtime)} · {m.name}
                    </span>
                  ))}
              </div>
              {!session.archived && (
                <div>
                  <button
                    type="button"
                    className="secondary"
                    disabled={launching}
                    onClick={() => editTask(pendingTask)}
                  >
                    {pendingTask.startMembers.length === 0 ? tr("选择成员") : tr("编辑任务")}
                  </button>
                  <button
                    type="button"
                    className="primary"
                    disabled={launching || pendingTask.startMembers.length === 0}
                    onClick={() => void launchTask(session.id, snapshot.revision)}
                  >
                    {launching
                      ? tr("正在启动…")
                      : tr("启动 {0} 人", pendingTask.startMembers.length)}
                  </button>
                </div>
              )}
            </div>
          )}
          {!pendingTask && turns.size === 0 && boundary === null && (!persisted || pageReady) && (
            <div className="chat-welcome">
              <img src={brandIcon} alt="" draggable={false} width={44} height={44} />
              <h1>{tr("今天想一起做什么？")}</h1>
            </div>
          )}
          {messages}
          {boundary === null &&
            !task &&
            latest &&
            latest.status !== "completed" &&
            !latest.reviewPause &&
            !running && (
              <div className="chat-result" role="status" data-run-state={latest.status}>
                <span>{statusNames[latest.status]}</span>
                {retryAvailable && (
                  <button
                    type="button"
                    className="secondary chat-retry"
                    title={tr("使用当前会话设置重试原消息，保留输入框中的草稿")}
                    disabled={!canStart || (!!latest.images.length && !!imageIssue)}
                    onClick={() => void send(latest)}
                  >
                    <RotateCcw size={14} aria-hidden="true" />
                    {tr("重试")}
                  </button>
                )}
                <p>{nativeText(latest.message)}</p>
                {retryAvailable && !!latest.images.length && imageIssue && (
                  <p>
                    {imageIssue}
                    {tr("，请先切换至支持原图的模型。")}
                  </p>
                )}
              </div>
            )}
        </ChatHistory>
        <div className="chat-bottom">
          {shownRun && (
            <AgentRuns
              key={shownRun.id}
              root={shownRun}
              peers={shownPeers}
              autoPlay={replayRun.current === shownRun.id}
              close={() => {
                replayRun.current = undefined;
                watch(undefined);
              }}
            />
          )}
          {detail && (
            <MemberDetails
              key={detail.id}
              sessionId={session.id}
              member={detail.member}
              initialRun={detail.id}
              close={() => setDetail(null)}
            />
          )}
          {conflict && (
            <div className="inline-message" role="alert">
              {tr("会话配置已更新，当前输入保留。")}
              <button className="text-button" type="button" onClick={() => setMemberEdit(null)}>
                {tr("载入最新配置")}
              </button>
            </div>
          )}
          {!permissionSupported && (
            <p className="inline-message" role="status">
              {tr("当前 Agent 暂不支持「")}
              {permissionLabels[member.permission]}
              {tr("」，请选择兼容工具或手动更改权限。")}
            </p>
          )}
          {missingService && !settingsLocked && (
            <p className="inline-message" role="status">
              {tr("原模型服务已移除，请在下方重新选择模型后继续。")}
            </p>
          )}
          {!missingService && invalidReasoning && (
            <p className="inline-message" role="status">
              {tr("当前模型不接受原思考强度，请重新选择。")}
            </p>
          )}
          {toolDisabled && (
            <p className="inline-message">
              {tr("此 Agent 已停用，请选择其他工具，或在设置中重新启用。")}
            </p>
          )}
          {!runnable && (
            <p className="inline-message">
              {runtimeName(member.runtime)} {tr("的执行适配仍在接入，可在下方切换工具。")}
            </p>
          )}
          {native && runtimeEntry?.installable && !toolDisabled && !runtimeEntry.runnable && (
            <p className="chat-setup">
              {installing
                ? tr("工具正在安装，可在设置中查看进度。")
                : runtimeEntry.needsNode
                  ? tr("已找到 Agent，只需补齐 Node.js 运行环境。")
                  : runtimeEntry.installed
                    ? tr("已检测到 CLI，需要兼容版本才能在此会话中使用。")
                    : tr("安装当前工具后即可开始对话。")}
              <button
                className="text-button"
                type="button"
                disabled={installing || !!working}
                onClick={() =>
                  void write(
                    "install_tool",
                    { runtimeId: member.runtime, repairOnly: runtimeEntry.needsNode },
                    runtimeEntry.needsNode ? tr("正在补齐运行环境…") : tr("正在开始安装…"),
                  )
                }
              >
                {installing
                  ? tr("正在安装…")
                  : runtimeEntry.needsNode
                    ? tr("补齐运行环境")
                    : runtimeEntry.installed
                      ? tr("安装兼容版本")
                      : tr("一键安装")}
              </button>
            </p>
          )}
          {!native && (
            <p className="chat-setup">
              {tr("这是界面预览。在 Windows 桌面应用中可连接工具并发送消息。")}
            </p>
          )}
          {(task?.mode === "discussThenBuild" || task?.mode === "discussPlan") &&
            progress &&
            latest &&
            !session.archived && (
              <DiscussionBar
                progress={progress}
                plan={page.plan}
                project={snapshot.projects.find((p) => p.id === projectId)?.name}
                production={production}
                sending={sending}
                saving={producing}
                disabled={launching || settingsLocked}
                inspect={() => openStage(latest)}
                adjust={() => production && editTask(task, { production: production.draft })}
                comment={() => composer.current?.focus()}
                confirm={() => void confirmProduction()}
              />
            )}
          {page.activeRun && !progress && (
            <button
              type="button"
              className="chat-running"
              aria-label={tr("查看当前运行")}
              onClick={() => watch(page.activeRun?.id)}
            >
              <span className="running-dot" />
              {nativeText(page.activeRun.message)}
            </button>
          )}
          {!pendingTask && (
            <form
              className="chat-composer"
              onSubmit={(e) => {
                e.preventDefault();
                void send();
              }}
            >
              {queued.length > 0 && (
                <MessageQueue
                  items={queued}
                  activeRoot={feedbackOpen ? latest.id : undefined}
                  running={running}
                  disabled={sending || producing || voice.active || openingProject}
                  archived={session.archived}
                  act={queuedAction}
                />
              )}
              <AttachmentTray
                files={files}
                disabled={sending || session.archived || openingProject}
                imageLabel={
                  imageIssue ||
                  (modelImages ? tr("图片 · 随消息发送") : tr("图片 · 模型能力待确认"))
                }
              />
              {hasImages && imageIssue && (
                <p className="attachment-issue" role="status">
                  {imageIssue}
                  {tr("，请更换选择或移除图片。")}
                </p>
              )}
              {hasImages && feedbackOpen && !imageIssue && (
                <p className="attachment-issue" role="status">
                  {tr("运行中可补充文字。附图已保留，任务结束后可一起发送。")}
                </p>
              )}
              <textarea
                ref={composer}
                data-guide="message"
                aria-label={sendLabel}
                placeholder={
                  !team
                    ? tr("说说你想完成的事…")
                    : feedbackOpen
                      ? tr("写下补充要求…")
                      : running
                        ? tr("可以先写下意见，等成员结束发言后发送…")
                        : hosted
                          ? tr("还想改哪里？只发给原主持人…")
                          : task.mode === "brainstorm"
                            ? tr("补充灵感或要求，让每个人继续独立构思…")
                            : task.mode === "discussPlan"
                              ? tr("补充限制或偏好，让原团队重新权衡…")
                              : discussion
                                ? tr("还想改哪里？发送意见，让原团队继续讨论…")
                                : tr("还想改哪里？原团队会在这个项目里继续…")
                }
                value={voice.preview ?? text}
                readOnly={voice.active || sending}
                maxLength={messageLimit}
                rows={1}
                aria-description={
                  feedbackOpen
                    ? tr("Enter 排队，Ctrl+Enter 立即插入，Shift+Enter 换行")
                    : tr("Enter 发送，Shift + Enter 换行")
                }
                disabled={session.archived || openingProject}
                onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  if (
                    e.key === "Enter" &&
                    !e.shiftKey &&
                    !e.nativeEvent.isComposing &&
                    e.nativeEvent.keyCode !== 229
                  ) {
                    e.preventDefault();
                    if (!e.repeat && !e.altKey)
                      void send(undefined, feedbackOpen && (e.ctrlKey || e.metaKey));
                  }
                }}
              />
              {feedbackOpen && (
                <div className="chat-queue-keys">
                  <span>{hosted ? tr("仅主持人") : tr("全体成员")}</span>
                  <span>{tr("Enter 排队 · Ctrl+Enter 插入")}</span>
                </div>
              )}
              <div className="chat-composer-actions">
                <div className="chat-options" data-guide="models">
                  <MessageAttachments
                    files={files}
                    onError={onError}
                    disabled={sending || session.archived || openingProject || voice.active}
                  />
                  <CompactSelect
                    label={
                      member.runtime
                        ? `${runtimeName(member.runtime)}${toolDisabled ? tr(" · 已停用") : ""}`
                        : tr("选择 Agent")
                    }
                    optionIcon={(value) => <AgentIcon runtime={value} />}
                    className="agent-trigger"
                    title={member.runtime ? runtimeName(member.runtime) : tr("选择 Agent")}
                    aria-label={tr("Agent 工具")}
                    value={member.runtime}
                    disabled={settingsLocked}
                    onValueChange={(value) =>
                      updateMember({
                        ...member,
                        ...selectRuntime(value, providers, snapshot.toolModels, member),
                        reasoning: "officialDefault",
                      })
                    }
                  >
                    {!runtimeEntry && (
                      <option value={member.runtime} disabled>
                        {member.runtime
                          ? tr("{0} · 已停用", runtimeName(member.runtime))
                          : tr("选择 Agent")}
                      </option>
                    )}
                    {Array.from(new Set(runtimes.map((r) => r.id)), (id) => (
                      <option key={id} value={id}>
                        {runtimeName(id)}
                      </option>
                    ))}
                  </CompactSelect>
                  <ModelPicker
                    key={member.runtime}
                    member={member}
                    compact
                    label={missingService ? tr("重新选择模型") : modelId || tr("选择模型")}
                    disabled={settingsLocked}
                    onSelect={(choice) => updateMember({ ...member, ...choice })}
                  />
                  <ReasoningField
                    efforts={efforts}
                    compact
                    disabled={settingsLocked}
                    value={member.reasoning}
                    onChange={(reasoning) => updateMember({ ...member, reasoning })}
                  />
                  <button
                    type="button"
                    aria-label={tr("Agent 设置")}
                    title={tr("会话提示词与工具")}
                    disabled={settingsLocked}
                    onClick={() => setEditing(true)}
                  >
                    <Settings2 size={14} />
                  </button>
                </div>
                {voice.button}
                {page.activeRun && (
                  <button
                    type="button"
                    className={feedbackOpen ? "chat-queue-stop" : "primary chat-send"}
                    aria-label={tr("停止当前成员")}
                    title={tr("只停止当前成员，整组停止请打开运行详情")}
                    disabled={page.activeRun?.status === "cancelling"}
                    onClick={() => {
                      void invoke("chat_cancel", { runId: page.activeRun?.id })
                        .then(() => reload.current())
                        .catch((e: unknown) => onError(errorMessage(e)));
                    }}
                  >
                    <Square size={15} fill="currentColor" />
                  </button>
                )}
                {(!page.activeRun || feedbackOpen) && (
                  <button
                    type={insertFirst ? "button" : "submit"}
                    onClick={
                      insertFirst ? () => void queuedAction(firstQueued, "insert") : undefined
                    }
                    className="primary chat-send"
                    aria-label={sendLabel}
                    title={
                      feedbackOpen
                        ? insertFirst
                          ? tr("插入第一条待发消息（Ctrl+Enter）")
                          : tr("Enter 排队，Ctrl+Enter 立即插入，Shift+Enter 换行")
                        : team
                          ? tr("{0}（Enter）", sendLabel)
                          : tr("发送消息（Enter），Shift + Enter 换行")
                    }
                    disabled={insertFirst ? sending || voice.active || session.archived : !canSend}
                  >
                    {insertFirst ? (
                      <CornerDownLeft size={17} />
                    ) : feedbackOpen ? (
                      <ListPlus size={19} />
                    ) : (
                      <ArrowUp size={19} />
                    )}
                  </button>
                )}
              </div>
            </form>
          )}

          {session.archived && (
            <p className="field-hint">{tr("此会话已归档，请在会话管理中恢复后继续。")}</p>
          )}
        </div>
        {editing && (
          <MemberEditor
            member={member}
            preset={task?.preset}
            prompts={task?.prompts}
            lockedLayers={!!task}
            onClose={() => setEditing(false)}
            onSave={(value) => {
              updateMember(value);
              setEditing(false);
            }}
          />
        )}
      </section>
    </QuoteParagraph.Provider>
  );
}
