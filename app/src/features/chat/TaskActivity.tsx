import { invoke } from "@tauri-apps/api/core";
import { ArrowUpRight, FolderOpen, UsersRound } from "lucide-react";
import { useEffect, useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import type { Snapshot, TaskMemberActivity, WorkTask } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { errorMessage } from "../../state/useApplication";
import { taskModes, teamLabel } from "../team/taskModes";
import { assignment } from "./agentMap";
import { MemberDetails, runStatus } from "./MemberDetails";
import { TaskDetails } from "./TaskDetails";

type Props = { task: WorkTask; snapshot: Snapshot; open: (id: string) => void };
const busy = (m: TaskMemberActivity) => m.status === "running" || m.status === "cancelling";

function useMembers(id: string) {
  const [members, setMembers] = useState<TaskMemberActivity[]>();
  const [error, setError] = useState("");
  useEffect(() => {
    const reads = watchChanges({
      subscribe: chatChanges(id),
      read: () => invoke<TaskMemberActivity[]>("task_activity", { sessionId: id }),
      update: (data) => {
        setMembers(data);
        setError("");
        return data.some(busy);
      },
      delay: 160,
      onError: (e) => setError(errorMessage(e)),
    });
    return () => reads.dispose();
  }, [id]);
  const active = members?.filter(busy).length ?? 0;
  const done = members?.filter((m) => m.status === "completed").length ?? 0;
  const stopped = members?.filter((m) => m.status === "cancelled").length ?? 0;
  const errors =
    members?.filter((m) => m.status === "failed" || m.status === "interrupted").length ?? 0;
  const approved = members?.filter((m) => m.position === "agreed").length ?? 0;
  const reviewing = members?.some((m) => m.position);
  const paused = members?.some((m) => m.status === "paused");
  const status =
    error ||
    (!members
      ? tr("读取中…")
      : !members.length
        ? tr("待启动")
        : stopped === members.length
          ? tr("已全部停止")
          : paused && approved !== members.length
            ? tr("讨论已暂停")
            : reviewing
              ? tr("{0}/{1} 人认可", approved, members.length)
              : active
                ? tr("{0} 人运行中", active)
                : done === members.length
                  ? tr("{0} 人已完成", done)
                  : tr("{0} 人完成", done));
  return { members, active, status, errors, done, reviewing };
}

export function TaskLink({ task, snapshot, open }: Props) {
  const { active, status, errors } = useMembers(task.sessionId);
  const session = snapshot.sessions.find((s) => s.id === task.sessionId);
  const project = snapshot.projects.find((p) => p.id === session?.projectId);
  if (!session) return null;
  return (
    <button className="task-link" type="button" onClick={() => open(task.sessionId)}>
      <UsersRound size={17} />
      <span>
        <strong>{teamLabel(task)}</strong>
        <small>
          {project?.name ?? session.title} · {taskModes[task.mode].label}
        </small>
      </span>
      <small data-live={!!active}>
        {status}
        {errors > 0 && tr(" · {0} 异常", errors)}
      </small>
      <ArrowUpRight size={14} />
    </button>
  );
}

function MemberLine({
  item,
  team,
  inspect,
}: {
  item: TaskMemberActivity;
  team: boolean;
  inspect: () => void;
}) {
  const { role, duty } = assignment(item.role);
  const position =
    item.status === "running" || item.status === "completed" ? item.position : undefined;
  const label =
    position === "agreed"
      ? tr("已认可")
      : position === "objected"
        ? tr("有异议")
        : position === "waiting"
          ? busy(item)
            ? tr("讨论中")
            : tr("未表态")
          : runStatus[item.status];
  return (
    <button type="button" className="task-member" data-state={item.status} onClick={inspect}>
      <span className="task-member-icon">
        <AgentIcon runtime={item.runtime} size={16} />
      </span>
      <strong title={item.role ? `${item.name} · ${item.role}` : item.name}>
        {role ?? item.name}
        {role && role !== item.name && <span className="task-identity"> · {item.name}</span>}
      </strong>
      <small data-position={position} title={runStatus[item.status]}>
        {label}
      </small>
      {team && duty && (
        <span className="task-member-duty" title={duty}>
          {duty}
        </span>
      )}
      {busy(item) && item.activity && <span className="task-member-text">{item.activity}</span>}
    </button>
  );
}

export function TaskActivity({ task, snapshot, open }: Props) {
  const { members, active, status, done, errors, reviewing } = useMembers(task.sessionId);
  const [selected, select] = useState<TaskMemberActivity>();
  const session = snapshot.sessions.find((s) => s.id === task.sessionId);
  const project = snapshot.projects.find((p) => p.id === session?.projectId);
  const [showAll, setAll] = useState(false);
  const first = session?.members[0];
  if (!session || !first) return null;
  const roster = [...session.members, ...task.collaborators];
  const inspecting =
    selected &&
    (roster.find((m) => m.id === selected.memberId) ?? {
      ...first,
      id: selected.memberId,
      name: selected.name,
      runtime: selected.runtime,
    });
  const current = snapshot.activeSessionId === session.id;
  const total = members?.length || task.startMembers.length;
  return (
    <section className="project-team" aria-label={tr("{0}的执行情况", teamLabel(task))}>
      <div className="task-project-name" title={project?.path}>
        <FolderOpen size={16} />
        <strong>{project?.name ?? tr("未关联项目")}</strong>
      </div>
      <div className="task-team-title">
        <span>
          {taskModes[task.mode].label} · {total} {tr("人")}
        </span>
        <h3>{teamLabel(task)}</h3>
        {session.title !== project?.name && session.title !== teamLabel(task) && (
          <p>{session.title}</p>
        )}
        {!current && (
          <button type="button" className="text-button" onClick={() => open(session.id)}>
            {tr("打开任务")} <ArrowUpRight size={13} />
          </button>
        )}
      </div>
      <div className="task-counts" data-live={!!active}>
        <strong>{status}</strong>
        {errors > 0 && (
          <span className="activity-error">
            {errors} {tr("人异常")}
          </span>
        )}
        {active > 0 && (
          <span>
            {reviewing ? tr("{0} 人讨论中", active) : tr("{0} / {1} 已完成", done, total)}
          </span>
        )}
      </div>
      {members?.[0] && (
        <TaskDetails
          compact
          key={members[0].runId}
          task={task}
          root={members[0].runId}
          members={members}
        />
      )}
      <div className="task-members">
        {!members?.length &&
          roster
            .filter((m) => task.startMembers.includes(m.id))
            .map((m) => (
              <div className="task-member" key={m.id}>
                <AgentIcon runtime={m.runtime} size={16} />
                <strong>{m.name}</strong>
                <small>{tr("已选择")}</small>
              </div>
            ))}
        {members?.slice(0, showAll ? undefined : 12).map((item) => (
          <MemberLine
            key={item.runId}
            item={item}
            team={task.mode !== "single"}
            inspect={() => select(item)}
          />
        ))}
        {!!members && members.length > 12 && (
          <button className="text-button" type="button" onClick={() => setAll(!showAll)}>
            {showAll ? tr("收起") : tr("查看全部 {0} 人", members.length)}
          </button>
        )}
      </div>
      {selected && inspecting && (
        <MemberDetails
          sessionId={session.id}
          member={inspecting}
          initialRun={selected.runId}
          close={() => select(undefined)}
        />
      )}
    </section>
  );
}
