import { invoke } from "@tauri-apps/api/core";
import { open as folderPicker } from "@tauri-apps/plugin-dialog";
import {
  BookmarkPlus,
  BookOpenCheck,
  Check,
  ChevronRight,
  ClipboardList,
  CodeXml,
  Coffee,
  Copy,
  Folder,
  Lightbulb,
  ListChecks,
  MessagesSquare,
  Network,
  Pencil,
  PenTool,
  Plus,
  Search,
  Trash2,
  UserRound,
  UserRoundPlus,
  UsersRound,
  X,
} from "lucide-react";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLocale } from "../../appearance";
import { AgentIcon } from "../../components/AgentIcon";
import { CompactSelect } from "../../components/CompactSelect";
import { Modal } from "../../components/Modal";
import type {
  Command,
  Member,
  Session,
  SessionPrompts,
  Snapshot,
  TaskMode,
  TaskRun,
  Team,
  TeamPrompt,
  WorkTask,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { useIntegrations } from "../../state/integrations";
import { errorMessage } from "../../state/useApplication";
import { runStatus } from "../chat/MemberDetails";
import { createMember, MemberEditor } from "./MemberEditor";
import { noPreset, noPrompts, PromptPanel } from "./PromptFields";
import { permissionLabels } from "./permissions";
import {
  addCopies,
  collaboration,
  type Production,
  rosterLimit,
  taskModeIds,
  taskModes,
  teamLabel,
  workerLimit,
} from "./taskModes";
import "./work.css";

export type TaskDraft = { production?: Production; retry?: boolean };
export type WorkEdit =
  | { type: "team"; team?: Team }
  | ({ type: "task"; task?: WorkTask; team?: Team; copy?: boolean } & TaskDraft);
type Common = {
  snapshot: Snapshot;
  busy: boolean;
  mutate: (command: Command) => Promise<Snapshot | null>;
  launch: (id: string, revision: number) => Promise<boolean>;
};
const newId = () => crypto.randomUUID();
const modeIcons = {
  brainstorm: Lightbulb,
  discussPlan: BookOpenCheck,
  discussThenBuild: ListChecks,
  create: PenTool,
  swarm: Network,
  single: UserRound,
};

function ModePicker({ mode, choose }: { mode: TaskMode; choose: (id: TaskMode) => void }) {
  return (
    <fieldset className="task-kinds" aria-label={tr("任务类型")}>
      {taskModeIds.map((id) => {
        const Icon = modeIcons[id];
        const { label, hint } = taskModes[id];
        return (
          <button
            key={id}
            type="button"
            aria-label={label}
            aria-pressed={id === mode}
            onClick={() => choose(id)}
          >
            <Icon size={18} strokeWidth={1.75} aria-hidden="true" />
            <span>
              <strong>{label}</strong>
              <small>{hint}</small>
            </span>
          </button>
        );
      })}
    </fieldset>
  );
}

function ModeGuide({ mode }: { mode: TaskMode }) {
  const { purpose, daily, coding } = taskModes[mode];
  return (
    <aside className="task-guide" aria-label={tr("适用场景")} aria-live="polite" aria-atomic="true">
      <div key={mode}>
        <strong>{purpose}</strong>
        <dl>
          <dt>
            <Coffee size={14} aria-hidden="true" />
            {tr("日常")}
          </dt>
          <dd>{daily}</dd>
          <dt>
            <CodeXml size={14} aria-hidden="true" />
            {tr("编程")}
          </dt>
          <dd>{coding}</dd>
        </dl>
      </div>
    </aside>
  );
}

function CollaborationPicker({
  hosted,
  choose,
  discussion,
}: {
  hosted: boolean;
  choose: (value: boolean) => void;
  discussion: boolean;
}) {
  return (
    <fieldset className="collaboration-picker" aria-label={tr("协作方式")}>
      <button type="button" aria-pressed={!hosted} onClick={() => choose(false)}>
        <strong>
          <UsersRound size={15} />
          {tr("自主协作")}
        </strong>
        <small>
          {discussion ? tr("适合交换不同观点，成员直接交流") : tr("适合分工清楚、能各自验证的工作")}
        </small>
      </button>
      <button type="button" aria-pressed={hosted} onClick={() => choose(true)}>
        <strong>
          <MessagesSquare size={15} />
          {tr("有主持人")} <span>{tr("+1 人")}</span>
        </strong>
        <small>
          {discussion ? tr("适合梳理分歧，成员仍独立判断") : tr("适合跨模块协调、处理冲突和汇总")}
        </small>
      </button>
    </fieldset>
  );
}

function BatchMembers({
  roster,
  limit,
  save,
  close,
}: {
  roster: Member[];
  limit: number;
  save: (members: Member[], source: Member) => void;
  close: () => void;
}) {
  const { runtimeName } = useIntegrations();
  const [sourceId, select] = useState(roster.at(-1)?.id);
  const [prefix, rename] = useState(tr("成员"));
  const remaining = limit - roster.length;
  const [amount, setAmount] = useState(String(Math.min(5, remaining)));
  const source = roster.find((m) => m.id === sourceId);
  const count = Number(amount);
  const valid = source && Number.isInteger(count) && count > 0 && count <= remaining;
  if (!source) return null;
  return (
    <Modal title={tr("批量添加成员")} icon={UserRoundPlus} onClose={close}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (valid) save(addCopies(roster, source, count, prefix), source);
        }}
      >
        <div className="dialog-body">
          <div className="model-field">
            <span>{tr("沿用成员配置")}</span>
            <CompactSelect
              aria-label={tr("沿用成员配置")}
              value={source.id}
              label={`${source.name} · ${runtimeName(source.runtime)}`}
              onValueChange={select}
            >
              {roster.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name} · {runtimeName(m.runtime)}
                </option>
              ))}
            </CompactSelect>
          </div>
          <div className="batch-entry">
            <label>
              {tr("名称前缀")}
              <input
                value={prefix}
                maxLength={36}
                placeholder={source.name}
                onChange={(e) => rename(e.target.value)}
              />
            </label>
            <label>
              {tr("添加人数")}
              <input
                type="number"
                min={1}
                max={remaining}
                required
                value={amount}
                onChange={(e) => setAmount(e.target.value)}
              />
            </label>
          </div>
          <p className="field-hint">
            {tr("最多")} {limit} {tr("位成员，还可添加")} {remaining}{" "}
            {tr("位。沿用所选成员的配置和分工。")}
          </p>
        </div>
        <footer className="modal-actions">
          <button className="secondary" type="button" onClick={close}>
            {tr("取消")}
          </button>
          <button className="primary" type="submit" disabled={!valid}>
            {valid ? tr("添加 {0} 人", count) : tr("添加成员")}
          </button>
        </footer>
      </form>
    </Modal>
  );
}

function Faces({ members }: { members: Member[] }) {
  return (
    <span className="work-faces" aria-hidden="true">
      {members.slice(0, 3).map((m) => (
        <span key={m.id}>
          <AgentIcon runtime={m.runtime} size={18} />
        </span>
      ))}
      {members.length > 3 && <span>+{members.length - 3}</span>}
    </span>
  );
}

export function WorkLibrary({
  snapshot,
  busy,
  mutate,
  launch,
  edit,
  open,
  onError,
}: Common & {
  edit: (edit: WorkEdit) => void;
  open: (id: string) => void;
  onError: (message: string) => void;
}) {
  const teams = snapshot.view === "teams";
  const [runs, setRuns] = useState<Map<string, TaskRun>>();
  const [search, query] = useState("");
  const [remove, ask] = useState<Team>();
  const [failed, report] = useState("");
  const [tab, setTab] = useState("全部");
  const [kind, setKind] = useState("");
  useEffect(() => {
    if (teams) return;
    const reads = watchChanges({
      subscribe: chatChanges(),
      read: () => invoke<TaskRun[]>("task_runs"),
      update: (data) => {
        setRuns(new Map(data.map((r) => [r.sessionId, r])));
        return data.some((r) => r.status === "running" || r.status === "cancelling");
      },
      delay: 160,
      onError: (e) => onError(errorMessage(e)),
    });
    return () => reads.dispose();
  }, [teams, onError]);
  const needle = search.toLowerCase().trim();
  const projects = new Map(snapshot.projects.map((p) => [p.id, p.name]));
  const hidden = new Set(snapshot.archivedProjects.map((p) => p.id));
  const sessions = new Map(teams ? [] : snapshot.sessions.map((s) => [s.id, s]));
  const teamRows = (teams ? snapshot.teams : [])
    .filter(
      (t) =>
        !needle ||
        `${t.name} ${t.members.map((m) => m.name).join(" ")}`.toLowerCase().includes(needle),
    )
    .reverse();
  const tasks = (teams ? [] : snapshot.tasks)
    .flatMap((task) => {
      const session = sessions.get(task.sessionId);
      if (
        !session ||
        session.archived ||
        hidden.has(session.projectId) ||
        (kind && task.mode !== kind)
      )
        return [];
      const run = runs?.get(task.sessionId);
      const type = !run
        ? "待启动"
        : run.status === "running" || run.status === "cancelling"
          ? "运行中"
          : "已结束";
      if (tab !== "全部" && type !== tab) return [];
      const project = projects.get(session.projectId);
      return !needle ||
        [session.title, task.goal, project, teamLabel(task), taskModes[task.mode].label]
          .join(" ")
          .toLowerCase()
          .includes(needle)
        ? [{ task, session, run, project }]
        : [];
    })
    .reverse();
  const count = teams ? teamRows.length : tasks.length;
  const create = () => edit(teams ? { type: "team" } : { type: "task" });
  const Icon = teams ? UsersRound : ClipboardList;
  return (
    <section className="work-library" aria-label={teams ? tr("团队管理") : tr("任务管理")}>
      <header className="work-toolbar">
        {!teams && (
          <div className="work-segments">
            {(["全部", "待启动", "运行中", "已结束"] as const).map((label) => (
              <button
                key={label}
                type="button"
                aria-pressed={tab === label}
                onClick={() => setTab(label)}
              >
                {tr(label)}
              </button>
            ))}
          </div>
        )}
        {!teams && (
          <CompactSelect
            aria-label={tr("筛选任务类型")}
            value={kind}
            label={
              taskModeIds.find((k) => k === kind)
                ? taskModes[kind as TaskMode].label
                : tr("全部类型")
            }
            onValueChange={setKind}
          >
            <option value="">{tr("全部类型")}</option>
            {taskModeIds.map((k) => (
              <option key={k} value={k}>
                {taskModes[k].label}
              </option>
            ))}
          </CompactSelect>
        )}
        <label className="work-search">
          <Search size={15} />
          <input
            type="search"
            aria-label={teams ? tr("搜索团队") : tr("搜索任务")}
            value={search}
            placeholder={teams ? tr("搜索团队或成员") : tr("搜索任务或项目")}
            onChange={(e) => query(e.target.value)}
          />
        </label>
        <button type="button" className="primary" disabled={busy} onClick={create}>
          <Plus size={16} />
          {teams ? tr("新建团队") : tr("新建任务")}
        </button>
      </header>
      {!teams && !runs ? (
        <p className="field-hint">{tr("正在读取任务…")}</p>
      ) : count === 0 ? (
        <div className="work-empty">
          <Icon size={30} strokeWidth={1.5} />
          <h2>
            {needle || (!teams && (tab !== "全部" || kind))
              ? tr("没有匹配的记录")
              : teams
                ? tr("组建你的团队")
                : tr("从一个目标开始")}
          </h2>
          {!needle && (teams || (!kind && tab === "全部")) && (
            <p>
              {teams
                ? tr("保存常用的 Agent 和分工，下次创建任务时可以直接选用。")
                : tr("选择任务类型和成员，也可以先保存目标。")}
            </p>
          )}
        </div>
      ) : (
        <div className="work-list">
          {teams
            ? teamRows.map((team) => (
                <div className="work-row" key={team.id}>
                  <button
                    type="button"
                    className="work-body"
                    onClick={() => edit({ type: "team", team })}
                  >
                    <Faces members={team.members} />
                    <span>
                      <strong>{team.name}</strong>
                      <small>
                        {team.members.length} {tr("名成员 ·")}{" "}
                        {projects.get(team.projectId) ?? tr("未关联项目")} ·{" "}
                        {team.members
                          .slice(0, 5)
                          .map((m) => m.name)
                          .join(tr("、"))}
                      </small>
                    </span>
                  </button>
                  <button
                    type="button"
                    className="work-use"
                    onClick={() => edit({ type: "task", team })}
                  >
                    {tr("用此团队新建任务")}
                    <ChevronRight size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={tr("编辑团队 {0}", team.name)}
                    onClick={() => edit({ type: "team", team })}
                  >
                    <Pencil size={15} />
                  </button>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={tr("删除团队 {0}", team.name)}
                    onClick={() => {
                      report("");
                      ask(team);
                    }}
                  >
                    <Trash2 size={15} />
                  </button>
                </div>
              ))
            : tasks.map(({ task, session, run, project }) => (
                <div className="work-row" key={session.id}>
                  <button
                    type="button"
                    className="work-body"
                    onClick={() => (run ? open(session.id) : edit({ type: "task", task }))}
                  >
                    <span className="work-indicator" data-status={run?.status ?? "idle"}>
                      <i />
                      {run ? runStatus[run.status] : tr("待启动")}
                    </span>
                    <span>
                      <strong>{session.title}</strong>
                      <small>
                        {[
                          taskModes[task.mode].label,
                          task.hostId ? tr("有主持人") : "",
                          project,
                          teamLabel(task),
                          run
                            ? tr("{0} 位参与", run.agents)
                            : tr(
                                "已选 {0} / {1} 人",
                                task.startMembers.length,
                                task.collaborators.length + 1,
                              ),
                          run?.errors ? tr("{0} 次异常", run.errors) : "",
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                      </small>
                    </span>
                  </button>
                  {!run ? (
                    <button
                      type="button"
                      className="work-use"
                      disabled={busy}
                      onClick={() =>
                        task.startMembers.length === 0
                          ? edit({ type: "task", task })
                          : void launch(session.id, snapshot.revision)
                      }
                    >
                      {task.startMembers.length === 0
                        ? tr("选择成员")
                        : tr("启动 {0} 人", task.startMembers.length)}
                    </button>
                  ) : (
                    <button type="button" className="work-use" onClick={() => open(session.id)}>
                      {tr("打开会话")}
                      <ChevronRight size={14} />
                    </button>
                  )}
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={tr("复制任务 {0}", session.title)}
                    title={tr("复制为新任务")}
                    onClick={() => edit({ type: "task", task, copy: true })}
                  >
                    <Copy size={15} />
                  </button>
                </div>
              ))}
        </div>
      )}
      {remove && (
        <Modal title={tr("删除团队？")} icon={Trash2} tone="danger" onClose={() => ask(undefined)}>
          <div className="dialog-body">
            <p>
              {tr("删除「")}
              {remove.name}
              {tr("」后，已经创建的任务仍保留原成员和分工。")}
            </p>
            {failed && <p role="alert">{failed}</p>}
          </div>
          <footer className="modal-actions">
            <button type="button" className="secondary" onClick={() => ask(undefined)}>
              {tr("取消")}
            </button>
            <button
              type="button"
              className="primary destructive"
              disabled={busy}
              onClick={async () => {
                if (await mutate({ type: "deleteTeam", teamId: remove.id })) ask(undefined);
                else report(tr("删除未完成，请检查团队是否有更新。"));
              }}
            >
              {tr("删除团队")}
            </button>
          </footer>
        </Modal>
      )}
    </section>
  );
}

// 输入任务描述、勾选其他成员时，名单中未变化的成员无需重绘图标和配置。
const RosterRow = memo(function RosterRow({
  member: m,
  checked,
  single,
  disabled,
  primary,
  personal,
  edit,
  toggle,
  remove,
}: {
  member: Member;
  checked?: boolean;
  single: boolean;
  disabled: boolean;
  primary: boolean;
  personal: boolean;
  edit: (member: Member) => void;
  toggle: (id: string, checked: boolean) => void;
  remove?: (id: string) => void;
}) {
  useLocale();
  const { runtimeName } = useIntegrations();
  return (
    <div className="work-member" data-selected={checked ?? false}>
      {checked !== undefined && (
        <label className="roster-check">
          <input
            type={single ? "radio" : "checkbox"}
            name={single ? "single-member" : undefined}
            aria-label={tr("启动 {0}", m.name)}
            checked={checked}
            disabled={disabled}
            onChange={(event) => toggle(m.id, event.target.checked)}
          />
          <Check className="roster-tick" aria-hidden="true" size={12} strokeWidth={3} />
        </label>
      )}
      <button
        type="button"
        className="work-body"
        aria-label={tr("配置 {0}", m.name)}
        onClick={() => edit(m)}
      >
        <AgentIcon runtime={m.runtime} size={22} />
        <span>
          <strong>
            {m.name}
            {primary && <em>{tr("会话窗口")}</em>}
          </strong>
          <small>
            {runtimeName(m.runtime)} ·{" "}
            {m.model?.modelId ?? m.nativeModel?.modelId ?? tr("工具默认模型")}
            {` · ${permissionLabels[m.permission]}`}
            {personal ? tr(" · 个人提示词") : ""}
          </small>
        </span>
        <Pencil size={14} />
      </button>
      {remove && (
        <button
          className="icon-button"
          type="button"
          aria-label={tr("移除 {0}", m.name)}
          onClick={() => remove(m.id)}
        >
          <X size={15} />
        </button>
      )}
    </div>
  );
});

export function WorkEditor({
  edit,
  snapshot,
  busy,
  error,
  launch,
  close,
  mutate,
}: Common & { edit: WorkEdit; error: string; close: () => void }) {
  const { runtimeName, initialAgent } = useIntegrations();
  const teamEdit = edit.type === "team";
  const task = edit.type === "task" ? edit.task : undefined;
  const production = edit.type === "task" ? edit.production : undefined;
  const producing = !!production;
  const fields = useRef<HTMLDivElement>(null);
  const retry = edit.type === "task" && edit.retry;
  const copy = edit.type === "task" && (edit.copy || producing || retry);
  const [mode, setMode] = useState<TaskMode>(
    production?.task.mode ??
      task?.mode ??
      (edit.team && edit.team.members.length >= 10 ? "swarm" : "create"),
  );
  const originalHost = production?.task.hostId ?? task?.hostId;
  const [hostId] = useState(() => originalHost ?? newId());
  const [hostChoice, chooseHost] = useState<boolean | undefined>(
    task || producing ? !!originalHost : undefined,
  );
  const discussion = !teamEdit && taskModes[mode].readOnly;
  const single = !teamEdit && mode === "single";
  const original = snapshot.sessions.find((s) => s.id === task?.sessionId);
  const [configuredHost, setConfiguredHost] = useState<Member | undefined>(() =>
    [
      ...(production?.session.members ?? original?.members ?? []),
      ...(production?.task.collaborators ?? task?.collaborators ?? []),
    ].find((member) => member.id === originalHost),
  );
  const [id] = useState(() =>
    teamEdit
      ? (edit.team?.id ?? newId())
      : production
        ? production.session.id
        : copy
          ? newId()
          : (task?.sessionId ?? newId()),
  );
  const [name, rename] = useState(
    teamEdit
      ? (edit.team?.name ?? "")
      : (production?.session.title ??
          Array.from(`${original?.title ?? ""}${retry ? tr(" · 重试") : copy ? tr(" 副本") : ""}`)
            .slice(0, 120)
            .join("")),
  );
  const [goal, setGoal] = useState(production?.task.goal ?? task?.goal ?? "");
  const [project, setProject] = useState(
    production?.session.projectId ??
      original?.projectId ??
      (edit.team?.projectId || snapshot.activeProjectId || snapshot.chatDraft?.projectId || ""),
  );
  const [teamName, setTeamName] = useState(edit.team?.name ?? task?.teamName ?? null);
  const [picked, pick] = useState(edit.team?.id ?? "");
  const [preset, setPreset] = useState<TeamPrompt>(edit.team?.preset ?? task?.preset ?? noPreset);
  const [prompts, setPrompts] = useState<SessionPrompts>(
    production?.task.prompts ?? (retry ? noPrompts : (task?.prompts ?? noPrompts)),
  );
  const [batch, setBatch] = useState(false);
  const [savingTemplate, template] = useState(false);
  const [templateName, nameTemplate] = useState("");
  const [rosterQuery, searchMembers] = useState("");
  const [editing, editMember] = useState<Member>();
  const [issue, fail] = useState("");
  const [saving, setSaving] = useState(false);
  const submitting = useRef(false);
  const [roster, setRoster] = useState<Member[]>(() => {
    if (production)
      return [...production.session.members, ...production.task.collaborators].filter(
        (m) => m.id !== originalHost,
      );
    if (edit.team) return edit.team.members;
    if (task && original)
      return [...original.members, ...task.collaborators].filter((m) => m.id !== originalHost);
    const selected = snapshot.sessions.find((s) => s.id === snapshot.activeSessionId)?.members[0];
    const primary = { ...createMember(tr("成员 1")), ...initialAgent };
    if (selected) {
      primary.runtime = selected.runtime;
      primary.model = selected.model;
      primary.nativeModel = selected.nativeModel;
      primary.reasoning = selected.reasoning;
      primary.bindings = selected.bindings;
      primary.mcpIds = selected.mcpIds;
      if (selected.permission === "readOnly") primary.permission = "readOnly";
    }
    return [primary];
  });
  const [selection, selectMembers] = useState<string[]>(() => {
    if (production) return production.task.startMembers.filter((id) => id !== originalHost);
    if (!task || copy) return [];
    return task.startMembers.filter((id) => id !== originalHost);
  });
  const change = useCallback((next: Member[]) => {
    if (next[0]) setRoster(next);
    const ids = new Set(next.map((m) => m.id));
    selectMembers((current) => current.filter((id) => ids.has(id)));
    pick("");
    setTeamName(null);
  }, []);
  const removeMember = useCallback(
    (id: string) => change(roster.filter((row) => row.id !== id)),
    [change, roster],
  );
  const toggle = useCallback(
    (id: string, checked: boolean) => {
      selectMembers((current) =>
        single ? [id] : checked ? [...current, id] : current.filter((key) => key !== id),
      );
    },
    [single],
  );
  const members = useMemo(
    () => (discussion ? roster.map((m) => ({ ...m, permission: "readOnly" as const })) : roster),
    [discussion, roster],
  );
  const primary = roster[0];
  if (!primary) return null;
  const disabled = busy || saving;
  const memberIds = new Set(members.map((m) => m.id));
  const selectedIds = selection.filter((id) => memberIds.has(id));
  const selected = new Set(selectedIds);
  const { host, total, needsSwarm } = collaboration(
    mode,
    selected.size,
    hostChoice ?? (roster.length === rosterLimit ? false : undefined),
  );
  const limit = teamEdit ? rosterLimit : workerLimit(mode, host);
  const hostSource = roster.find((member) => member.id === selectedIds[0]) ?? primary;
  let hostName = tr("主持人");
  for (let i = 2; roster.some((member) => member.name === hostName); i++)
    hostName = tr("主持人 {0}", i);
  const facilitator = configuredHost ?? { ...hostSource, id: hostId, name: hostName, prompt: "" };
  const activeHost =
    !teamEdit && host
      ? discussion
        ? { ...facilitator, permission: "readOnly" as const }
        : facilitator
      : undefined;
  const taskIds = new Set(memberIds);
  if (activeHost) taskIds.add(hostId);
  const teamPreset = {
    ...preset,
    modes: Object.fromEntries(Object.entries(preset.modes).filter(([id]) => memberIds.has(id))),
  };
  const activePreset = {
    ...preset,
    modes: Object.fromEntries(Object.entries(preset.modes).filter(([id]) => taskIds.has(id))),
  };
  const activePrompts = {
    ...prompts,
    members: Object.fromEntries(Object.entries(prompts.members).filter(([id]) => taskIds.has(id))),
  };
  const tooMany = !teamEdit && host && members.length >= rosterLimit;
  const canLaunch = selected.size > 0 && total <= snapshot.maxConcurrentRuns;
  const goalLength = Array.from(goal).length;
  const canSave =
    !!(teamEdit ? name : goal).trim() &&
    !disabled &&
    (teamEdit || (!tooMany && !needsSwarm && goalLength <= 20000));
  const filter = members.length > 8 ? rosterQuery.toLowerCase().trim() : "";
  function add() {
    const m = createMember(tr("成员 {0}", roster.length + 1));
    const first = roster[0];
    if (first) {
      m.runtime = first.runtime;
      m.permission = first.permission;
      m.model = first.model;
      m.nativeModel = first.nativeModel;
      m.reasoning = first.reasoning;
    }
    editMember(m);
  }
  async function save(start: boolean) {
    if (!canSave || (start && !canLaunch) || submitting.current || !primary) return;
    submitting.current = true;
    setSaving(true);
    fail("");
    try {
      if (teamEdit) {
        const saved = await mutate({
          type: "saveTeam",
          team: { id, name: name.trim(), members, projectId: project, preset: activePreset },
        });
        if (saved) close();
        return;
      }
      const session: Session = {
        id,
        title:
          name.trim() ||
          Array.from(goal.trim().split("\n")[0] ?? "")
            .slice(0, 60)
            .join(""),
        projectId: project,
        members: [members[0] ?? primary],
        archived: false,
      };
      const task: WorkTask = {
        sessionId: id,
        hostId: host ? hostId : undefined,
        mode,
        goal: goal.trim(),
        teamName: !single ? teamName : null,
        collaborators: activeHost ? [...members.slice(1), activeHost] : members.slice(1),
        startMembers: selectedIds,
        preset: activePreset,
        prompts: activePrompts,
      };
      const saved = await mutate(
        production ? { ...production, session, task } : { type: "saveTask", session, task },
      );
      if (!saved) return;
      if (start) {
        if ((await launch(id, saved.revision)) || producing) close();
        else fail(tr("任务已保存，尚未成功启动。"));
      } else {
        if (snapshot.view !== "tasks") await mutate({ type: "navigate", view: "tasks" });
        close();
      }
    } finally {
      setSaving(false);
      submitting.current = false;
    }
  }
  return (
    <Modal
      className={`work-editor${teamEdit ? "" : " task-editor"}`}
      title={
        teamEdit
          ? edit.team
            ? tr("编辑团队")
            : tr("新建团队")
          : producing
            ? tr("制作成员与权限")
            : retry
              ? tr("重新创建任务")
              : task && !copy
                ? tr("编辑任务")
                : tr("新建任务")
      }
      onClose={() => {
        if (!disabled) close();
      }}
    >
      <div className="work-content">
        {!teamEdit && !producing && (
          <ModePicker
            mode={mode}
            choose={(next) => {
              if (next === "single") selectMembers((chosen) => chosen.slice(0, 1));
              setMode(next);
              fields.current?.scrollTo({ top: 0 });
            }}
          />
        )}
        <div className="work-fields" ref={fields}>
          {!teamEdit && !producing && <ModeGuide mode={mode} />}
          <label>
            {teamEdit ? tr("团队名称") : tr("任务名称")}
            <input
              aria-label={teamEdit ? tr("团队名称") : tr("任务名称")}
              maxLength={teamEdit ? 80 : 120}
              value={name}
              placeholder={teamEdit ? tr("给团队取个名字") : tr("可选，留空时使用目标首行")}
              onChange={(e) => rename(e.target.value)}
            />
          </label>
          {!teamEdit && (
            <>
              <label>
                {producing ? tr("全员认可的方案") : tr("任务目标")}
                <textarea
                  readOnly={producing}
                  rows={producing ? 7 : 4}
                  value={goal}
                  placeholder={tr("希望完成什么？可以写下交付物和重要要求。")}
                  onChange={(e) => setGoal(e.target.value)}
                />
              </label>
              {producing && (
                <p className="field-hint">{tr("要改方案，请回到会话补充意见，让团队继续讨论。")}</p>
              )}
              {goalLength > 20000 && (
                <p role="alert">
                  {tr("已保留全部内容。请精简")} {goalLength - 20000} {tr("字后保存。")}
                </p>
              )}
            </>
          )}
          <div className="work-context">
            <Folder size={15} />
            <CompactSelect
              aria-label={teamEdit ? tr("团队项目") : tr("任务项目")}
              value={project}
              label={
                snapshot.projects.find((p) => p.id === project)?.name ??
                (producing ? tr("自动创建独立项目") : tr("不使用项目"))
              }
              onValueChange={async (value) => {
                if (value !== "__pick__") {
                  setProject(value);
                  return;
                }
                try {
                  const path = await folderPicker({
                    directory: true,
                    multiple: false,
                    title: tr("打开项目文件夹"),
                  });
                  if (!path) return;
                  const next = await mutate({ type: "addProject", path });
                  if (next?.activeProjectId) setProject(next.activeProjectId);
                } catch (e) {
                  fail(errorMessage(e));
                }
              }}
            >
              <option value="">{producing ? tr("自动创建独立项目") : tr("不使用项目")}</option>
              {snapshot.projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
              <option value="__pick__">{tr("打开项目文件夹…")}</option>
            </CompactSelect>
            {discussion && (
              <span className="work-readonly">
                {mode === "discussThenBuild"
                  ? tr("全员只读讨论，认可方案后等你确认制作")
                  : mode === "discussPlan"
                    ? tr("全员只读，认可同一版方案后结束")
                    : tr("独立构思，只读，互不可见")}
              </span>
            )}
          </div>
          {producing && !discussion && (
            <p className="field-hint">
              {tr("已选中原讨论成员。点击成员可调整文件权限和分工，确认后直接开始制作。")}
            </p>
          )}
          {!teamEdit && !single && mode !== "brainstorm" && !producing && (
            <CollaborationPicker hosted={host} choose={chooseHost} discussion={discussion} />
          )}
          {activeHost && (
            <button
              className="work-body work-host"
              type="button"
              aria-label={tr("单独设置主持人")}
              onClick={() => editMember(facilitator)}
            >
              <AgentIcon runtime={activeHost.runtime} size={22} />
              <span>
                <strong>
                  {activeHost.name === "主持人" ? tr("主持人") : activeHost.name + tr(" · 主持人")}
                </strong>
                <small>
                  {runtimeName(activeHost.runtime)} ·{" "}
                  {activeHost.model?.modelId ??
                    activeHost.nativeModel?.modelId ??
                    tr("工具默认模型")}
                  {` · ${permissionLabels[activeHost.permission]} · ${configuredHost ? tr("独立配置") : tr("沿用首位工作成员的配置")}`}
                </small>
              </span>
              <span className="work-host-edit">
                <Pencil size={13} />
                {tr("单独设置")}
              </span>
            </button>
          )}
          {!teamEdit && snapshot.teams.length > 0 && (
            <CompactSelect
              aria-label={tr("选择团队")}
              value={picked}
              label={teamName ?? tr("临时组队")}
              onValueChange={(value) => {
                const team = snapshot.teams.find((t) => t.id === value);
                if (team) {
                  pick(value);
                  setTeamName(team.name);
                  setRoster(team.members);
                  setPreset({
                    ...team.preset,
                    modes: { ...team.preset.modes, [hostId]: preset.modes[hostId] ?? "append" },
                  });
                  setPrompts({
                    ...prompts,
                    members: prompts.members[hostId] ? { [hostId]: prompts.members[hostId] } : {},
                  });
                  selectMembers([]);
                  if (team.projectId && snapshot.projects.some((p) => p.id === team.projectId))
                    setProject(team.projectId);
                  searchMembers("");
                } else {
                  pick("");
                  setTeamName(null);
                  setRoster([{ ...createMember(tr("成员 1")), ...initialAgent }]);
                  setPreset({ ...noPreset, modes: { [hostId]: preset.modes[hostId] ?? "append" } });
                  setPrompts({
                    ...prompts,
                    members: prompts.members[hostId] ? { [hostId]: prompts.members[hostId] } : {},
                  });
                  selectMembers([]);
                  searchMembers("");
                }
              }}
            >
              <option value="">{tr("临时组队")}</option>
              {snapshot.teams.map((team) => (
                <option key={team.id} value={team.id}>
                  {team.name} · {team.members.length} {tr("人")}
                </option>
              ))}
            </CompactSelect>
          )}
          <PromptPanel
            preset={preset}
            prompts={teamEdit ? undefined : prompts}
            updatePreset={setPreset}
            updatePrompts={setPrompts}
            single={single}
          />
          <div className="roster-toolbar">
            <strong>
              {teamEdit ? tr("成员") : tr("本次启动")}{" "}
              <span aria-live="polite">
                {teamEdit
                  ? `${members.length} / ${limit}`
                  : tr("已选 {0} / 上限 {1} 人", selected.size, limit)}
              </span>
            </strong>
            {members.length > 8 && (
              <input
                type="search"
                aria-label={tr("查找成员")}
                placeholder={tr("查找成员或工具")}
                value={rosterQuery}
                onChange={(e) => searchMembers(e.target.value)}
              />
            )}
            {!single && roster.length < limit && (
              <>
                <button type="button" className="work-use" onClick={add}>
                  <Plus size={14} />
                  {tr("添加成员")}
                </button>
                <button type="button" className="work-use" onClick={() => setBatch(true)}>
                  <UserRoundPlus size={14} />
                  {tr("批量添加")}
                </button>
              </>
            )}
          </div>
          {!teamEdit && (
            <div className="roster-selection">
              <span>
                {host
                  ? tr("{0} 位工作成员 + 1 位主持人", selected.size)
                  : tr("名单 {0} 人", members.length)}
                {tr(" · 当前并发上限 {0} 人", snapshot.maxConcurrentRuns)}
              </span>
              {!single && (
                <button
                  type="button"
                  className="text-button"
                  disabled={members.length > limit}
                  title={members.length > limit ? tr("最多选择 {0} 人", limit) : undefined}
                  onClick={() => selectMembers(members.map((m) => m.id))}
                >
                  {tr("全选")}
                </button>
              )}
              <button
                type="button"
                className="text-button"
                disabled={!selected.size}
                onClick={() => selectMembers([])}
              >
                {tr("清空")}
              </button>
            </div>
          )}
          <div className="work-roster">
            {members.map((m) =>
              filter &&
              ![m.name, runtimeName(m.runtime), m.prompt]
                .join(" ")
                .toLowerCase()
                .includes(filter) ? null : (
                <RosterRow
                  key={m.id}
                  member={m}
                  checked={teamEdit ? undefined : selected.has(m.id)}
                  single={single}
                  disabled={!single && !selected.has(m.id) && selected.size >= limit}
                  primary={!single && !teamEdit && !host && selectedIds[0] === m.id}
                  personal={!!m.prompt && preset.modes[m.id] !== "inherit"}
                  edit={editMember}
                  toggle={toggle}
                  remove={!single && members.length > 1 ? removeMember : undefined}
                />
              ),
            )}
          </div>
          {!teamEdit && !single && mode !== "swarm" && members.length >= limit && !producing && (
            <p className="field-hint" role={needsSwarm ? "alert" : undefined}>
              {needsSwarm
                ? tr("已超过 {0} 位工作成员上限，请减少勾选或", limit)
                : tr("如需 10 位及以上工作成员，请")}
              <button type="button" className="text-button" onClick={() => setMode("swarm")}>
                {tr("切换到 Agent 集群")}
              </button>
            </p>
          )}
          {tooMany && (
            <p className="field-hint" role="alert">
              {tr("主持人需要一个名额，当前名单已满")} {rosterLimit} {tr("人。")}
            </p>
          )}
          {!single && !teamEdit && !teamName && (
            <button type="button" className="work-use save-as-team" onClick={() => template(true)}>
              <BookmarkPlus size={14} />
              {tr("存为团队")}
            </button>
          )}
          <p className="field-hint">
            {teamEdit
              ? tr("保存团队只保留名单、项目和预设。点击成员可设置工具、模型、权限和提示词。")
              : single
                ? tr("这位 Agent 独立完成本次请求，仍可为新任务创建团队。")
                : mode === "brainstorm"
                  ? tr("每个人独立构思，只看到你的要求和自己的回答。补充会分别发给原成员。")
                  : selected.size
                    ? host
                      ? tr(
                          "主持人负责协调和汇总。你的插话和后续修改只发给主持人，由它决定如何分工。成员仍可直接交流。",
                        )
                      : tr(
                          "你的插话和后续修改会分别发给全体成员。每个人根据自己的职责判断如何处理，也可以直接交流。",
                        )
                    : tr("暂时不选人也可以保存任务。")}
          </p>
          {!teamEdit && total > snapshot.maxConcurrentRuns && (
            <p className="field-hint">
              {tr("当前并发上限为")} {snapshot.maxConcurrentRuns}
              {tr("。可以先保存任务，调整并发上限后再启动。")}
            </p>
          )}
          {(error || issue) && <p role="alert">{[issue, error].filter(Boolean).join(" ")}</p>}
        </div>
      </div>
      <footer className="modal-actions">
        <button type="button" className="secondary" disabled={disabled} onClick={close}>
          {tr("取消")}
        </button>
        {teamEdit ? (
          <button
            type="button"
            className="primary"
            disabled={!canSave}
            onClick={() => void save(false)}
          >
            <Check size={15} />
            {tr("保存团队")}
          </button>
        ) : (
          <>
            {!producing && (
              <button
                type="button"
                className="secondary"
                disabled={!canSave}
                onClick={() => void save(false)}
              >
                {tr("保存任务")}
              </button>
            )}
            <button
              type="button"
              className="primary"
              disabled={!canSave || !canLaunch}
              onClick={() => void save(true)}
            >
              {selected.size
                ? tr("{0} {1} 人", producing ? tr("确认方案并制作 ·") : tr("启动"), total)
                : tr("请先选择成员")}
            </button>
          </>
        )}
      </footer>
      {batch && (
        <BatchMembers
          roster={roster}
          limit={limit}
          save={(next, source) => {
            const modes = { ...preset.modes };
            const layers = { ...prompts.members };
            for (const added of next.slice(roster.length)) {
              modes[added.id] = preset.modes[source.id] ?? "append";
              const layer = prompts.members[source.id];
              if (layer) layers[added.id] = { ...layer };
            }
            setPreset({ ...preset, modes });
            setPrompts({ ...prompts, members: layers });
            change(next);
            searchMembers("");
            setBatch(false);
          }}
          close={() => setBatch(false)}
        />
      )}
      {savingTemplate && (
        <Modal title={tr("存为团队")} icon={BookmarkPlus} onClose={() => template(false)}>
          <form
            onSubmit={async (e) => {
              e.preventDefault();
              if (!templateName.trim() || disabled) return;
              const team = {
                id: newId(),
                name: templateName.trim(),
                members: roster,
                projectId: project,
                preset: teamPreset,
              };
              if (await mutate({ type: "saveTeam", team })) {
                pick(team.id);
                setTeamName(team.name);
                template(false);
              }
            }}
          >
            <div className="dialog-body">
              <label className="model-field">
                {tr("团队名称")}
                <input
                  maxLength={80}
                  required
                  value={templateName}
                  onChange={(e) => nameTemplate(e.target.value)}
                />
              </label>
              {error && <p role="alert">{error}</p>}
            </div>
            <footer className="modal-actions">
              <button type="button" className="secondary" onClick={() => template(false)}>
                {tr("取消")}
              </button>
              <button type="submit" className="primary" disabled={!templateName.trim() || disabled}>
                {tr("保存团队")}
              </button>
            </footer>
          </form>
        </Modal>
      )}
      {editing && (
        <MemberEditor
          key={editing.id}
          title={editing.id === hostId ? tr("主持人设置") : undefined}
          member={discussion ? { ...editing, permission: "readOnly" } : editing}
          permissionCeiling={discussion ? "readOnly" : "full"}
          preset={preset}
          prompts={teamEdit ? undefined : prompts}
          onClose={() => editMember(undefined)}
          onSave={(value, memberMode, layer) => {
            setPreset({ ...preset, modes: { ...preset.modes, [value.id]: memberMode } });
            setPrompts({ ...prompts, members: { ...prompts.members, [value.id]: layer } });
            const original =
              value.id === hostId ? facilitator : roster.find((m) => m.id === value.id);
            const updated = discussion
              ? { ...value, permission: original?.permission ?? primary.permission }
              : value;
            if (value.id === hostId) {
              setConfiguredHost(updated);
            } else if (original) {
              setRoster(roster.map((m) => (m.id === value.id ? updated : m)));
            } else {
              change([...roster, updated]);
              searchMembers("");
            }
            editMember(undefined);
          }}
        />
      )}
    </Modal>
  );
}
