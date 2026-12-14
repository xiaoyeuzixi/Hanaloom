import { invoke } from "@tauri-apps/api/core";
import { ArrowUpRight, FolderOpen, UsersRound } from "lucide-react";
import { useEffect, useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import type { Snapshot, TaskMemberActivity, WorkTask } from "../../generated/contracts";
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
      ? "读取中…"
      : !members.length
        ? "待启动"
        : stopped === members.length
          ? "已全部停止"
          : paused && approved !== members.length
            ? "讨论已暂停"
            : reviewing
              ? `${approved}/${members.length} 人认可`
              : active
                ? `${active} 人运行中`
                : done === members.length
                  ? `${done} 人已完成`
                  : `${done} 人完成`);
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
        {errors > 0 && ` · ${errors} 异常`}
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
      ? "已认可"
      : position === "objected"
        ? "有异议"
        : position === "waiting"
          ? busy(item)
            ? "讨论中"
            : "未表态"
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
    <section className="project-team" aria-label={`${teamLabel(task)}的执行情况`}>
      <div className="task-project-name" title={project?.path}>
        <FolderOpen size={16} />
        <strong>{project?.name ?? "未关联项目"}</strong>
      </div>
      <div className="task-team-title">
        <span>
          {taskModes[task.mode].label} · {total} 人
        </span>
        <h3>{teamLabel(task)}</h3>
        {session.title !== project?.name && session.title !== teamLabel(task) && (
          <p>{session.title}</p>
        )}
        {!current && (
          <button type="button" className="text-button" onClick={() => open(session.id)}>
            打开任务 <ArrowUpRight size={13} />
          </button>
        )}
      </div>
      <div className="task-counts" data-live={!!active}>
        <strong>{status}</strong>
        {errors > 0 && <span className="activity-error">{errors} 人异常</span>}
        {active > 0 && (
          <span>{reviewing ? `${active} 人讨论中` : `${done} / ${total} 已完成`}</span>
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
                <small>已选择</small>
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
            {showAll ? "收起" : `查看全部 ${members.length} 人`}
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
