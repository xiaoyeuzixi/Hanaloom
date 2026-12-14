import type { AgentFlow, AgentSignal, AgentWait, ChatRun } from "../../generated/contracts";
import { tr } from "../../i18n.ts";

export type Phase = "working" | "waiting" | "done" | "error" | "stopped" | "stopping";
export const phaseText: Record<Phase, string> = {
  get working() {
    return tr("工作中");
  },
  get waiting() {
    return tr("等待中");
  },
  get done() {
    return tr("已完成");
  },
  get error() {
    return tr("异常");
  },
  get stopped() {
    return tr("已停止");
  },
  get stopping() {
    return tr("停止中");
  },
};
export type Agent = {
  id: string;
  name: string;
  identity: string;
  duty?: string;
  tool: string;
  ordinal: number;
  run: ChatRun;
  parent?: string;
  phase: Phase;
  waitingFor: string[];
};

/** 角色来自公开分工。保留成员原名，避免把职责文字当成可寻址的成员名。 */
export function assignment(value?: string) {
  const raw = value?.trim();
  if (!raw) return {};
  const separator = raw.search(/[｜|]/);
  if (separator < 0) return raw.length <= 12 ? { role: raw } : { duty: raw };
  return {
    role: raw.slice(0, separator).trim() || undefined,
    duty: raw.slice(separator + 1).trim() || undefined,
  };
}

export function agentLabel(agent: Agent) {
  return [...new Set([agent.name, agent.identity, agent.tool, agent.duty].filter(Boolean))].join(
    " · ",
  );
}
export function phase(run: ChatRun, waiting = false): Phase {
  switch (run.status) {
    case "running":
      return waiting ? "waiting" : "working";
    case "completed":
      return "done";
    case "cancelling":
      return "stopping";
    case "cancelled":
      return "stopped";
    default:
      return "error";
  }
}

export function countsFor(members: readonly Agent[]) {
  const counts = { working: 0, waiting: 0, done: 0, error: 0, stopped: 0, stopping: 0 };
  for (const a of members) counts[a.phase]++;
  return counts;
}

/** 手动选中的成员彼此平级，只有真实邀请才登记父子关系。 */
export function buildNetwork(
  root: ChatRun,
  peers: readonly ChatRun[],
  waiting: readonly AgentWait[],
  runtimeName: (runtime: string) => string,
  roles: AgentFlow["roles"] = {},
) {
  const byRun = new Map([root, ...peers].map((run) => [run.id, run]));
  const waits = new Map<string, string[]>();
  for (const w of waiting) {
    const list = waits.get(w.runId) ?? [];
    const target = w.targetRun ? byRun.get(w.targetRun) : undefined;
    if (target) list.push(target.sessionId);
    waits.set(w.runId, list);
  }
  const byAgent = new Map<string, Agent>();
  const names = new Map<string, number>();
  const toolCounts = new Map<string, number>();
  const calls: Array<{ source: string; target: string }> = [];
  for (const run of byRun.values()) {
    const id = run.sessionId;
    const parent = run.peer?.parentRun ? byRun.get(run.peer.parentRun)?.sessionId : undefined;
    if (parent && parent !== id) calls.push({ source: parent, target: id });
    const tool = runtimeName(run.member.runtime);
    const ordinal = (toolCounts.get(run.member.runtime) ?? 0) + 1;
    toolCounts.set(run.member.runtime, ordinal);
    const configured = run.member.name.trim();
    const identity =
      configured && configured !== "助手" && configured !== run.member.runtime ? configured : tool;
    const { role, duty } = assignment(roles[run.id]);
    const base = role ?? identity;
    const number = (names.get(base) ?? 0) + 1;
    names.set(base, number);
    const name = number === 1 ? base : `${base} ${number}`;
    const wait = waits.get(run.id);
    byAgent.set(id, {
      id,
      name,
      identity,
      duty,
      tool,
      ordinal,
      run,
      parent,
      phase: phase(run, wait !== undefined),
      waitingFor: wait ?? [],
    });
  }
  const members = [...byAgent.values()];
  const forRun = (id: string) => byAgent.get(byRun.get(id)?.sessionId ?? "");
  return { members, byAgent, byRun, forRun, calls, counts: countsFor(members) };
}
export type AgentNetwork = ReturnType<typeof buildNetwork>;

/** 侧栏折叠连续重复动作，回放仍以每次事件的独立序号定位。 */
export function signalGroups(events: readonly AgentSignal[]) {
  const groups: { event: AgentSignal; first: number; count: number }[] = [];
  for (const event of events) {
    const last = groups.at(-1);
    if (
      last &&
      !event.post &&
      !last.event.post &&
      last.event.sourceRun === event.sourceRun &&
      last.event.targetRun === event.targetRun &&
      last.event.kind === event.kind
    ) {
      last.count++;
      last.event = event;
    } else groups.push({ event, first: event.sequence, count: 1 });
  }
  return groups;
}

/** 对话双方按加入顺序站位。回信只反转传播方向，放大只影响展示。 */
export function exchange(network: AgentNetwork, event?: AgentSignal) {
  if (!event) return;
  const source = network.forRun(event.sourceRun);
  const target = network.forRun(event.targetRun);
  if (!source || !target || source.id === target.id) return;
  const reverse = network.members.indexOf(source) > network.members.indexOf(target);
  return { left: reverse ? target : source, right: reverse ? source : target, reverse };
}

/** 同批回执全部在成员栏标明，只放大最新一条，历史浏览不会产生新的收发。 */
export function activeMembers(network: AgentNetwork, pulses: readonly AgentSignal[]) {
  const activity = new Map<string, { sent: number; read: number }>();
  const mark = (a: Agent, key: "sent" | "read") => {
    const counts = activity.get(a.id) ?? { sent: 0, read: 0 };
    counts[key]++;
    activity.set(a.id, counts);
  };
  for (const pulse of pulses) {
    const source = network.forRun(pulse.sourceRun);
    const target = network.forRun(pulse.targetRun);
    if (source && target && source !== target) {
      mark(source, "sent");
      mark(target, "read");
    }
  }
  return activity;
}
