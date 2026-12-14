import type {
  ChatRun,
  Command,
  Member,
  Session,
  TaskMode,
  TeamPlan,
  WorkTask,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";

/** 场景说明只在表单展示，不写入任务目标、成员配置或提示词。 */
export const taskModes = {
  brainstorm: {
    get label() {
      return tr("头脑风暴");
    },
    get hint() {
      return tr("各自独立找灵感");
    },
    get purpose() {
      return tr("还没想好做什么？成员独立构思，互相看不到消息和答案。你可以直接查看多种创意。");
    },
    get daily() {
      return tr("活动主题、故事设定、品牌起名、礼物创意。");
    },
    get coding() {
      return tr("产品功能灵感、交互新玩法、可视化创意、原型构思。");
    },
    readOnly: true,
  },
  discussPlan: {
    get label() {
      return tr("讨论方案");
    },
    get hint() {
      return tr("共同选出一份方案");
    },
    get purpose() {
      return tr(
        "目标明确，需要决定怎么做？成员比较取舍，逐一核对同一版方案。全员认可后直接给出建议，无需你确认。",
      );
    },
    get daily() {
      return tr("旅行规划、装修取舍、家庭采购比较、活动预算安排。");
    },
    get coding() {
      return tr("技术选型、架构评审、故障复盘、迁移与回滚方案。");
    },
    readOnly: true,
  },
  discussThenBuild: {
    get label() {
      return tr("讨论后制作");
    },
    get hint() {
      return tr("先定方案，等你确认");
    },
    get purpose() {
      return tr("需要先确定方案再动手？全员认可后，由你确认开始制作。");
    },
    get daily() {
      return tr("商业计划、活动策划、品牌设计、长篇创作。");
    },
    get coding() {
      return tr("新项目开发、架构重构、数据库迁移、复杂功能设计。");
    },
    readOnly: true,
  },
  create: {
    get label() {
      return tr("团队创作");
    },
    get hint() {
      return tr("协作完成可交付的成果");
    },
    get purpose() {
      return tr("适合可以分工协作、共同完成的复杂项目。");
    },
    get daily() {
      return tr("研究报告、市场调研、专题内容制作、多媒体创作。");
    },
    get coding() {
      return tr("前后端协同开发、多模块功能实现、开发与测试、跨模块问题修复。");
    },
    readOnly: false,
  },
  swarm: {
    get label() {
      return tr("Agent 集群");
    },
    get hint() {
      return tr("并行处理大量独立任务");
    },
    get purpose() {
      return tr("适合大规模、可拆分、可并行处理的任务。");
    },
    get daily() {
      return tr("海量资料整理、大规模市场调查、批量文档分析、数据交叉核验。");
    },
    get coding() {
      return tr("大型仓库审查、批量代码迁移、多模块重构、大规模测试与兼容性检查。");
    },
    readOnly: false,
  },
  single: {
    get label() {
      return tr("单 Agent");
    },
    get hint() {
      return tr("独立完成一项工作");
    },
    get purpose() {
      return tr("适合需要连贯思考、统一风格与精细打磨的任务。");
    },
    get daily() {
      return tr("文章撰写、翻译润色、个人助理、创意作品制作。");
    },
    get coding() {
      return tr("独立网页、三维动画、组件开发、脚本编写、复杂 Bug 排查。");
    },
    readOnly: false,
  },
} satisfies Record<
  TaskMode,
  { label: string; hint: string; purpose: string; daily: string; coding: string; readOnly: boolean }
>;

export const taskModeIds = Object.keys(taskModes) as TaskMode[];

export const rosterLimit = 400;

/** 小团队按工作成员计数。集群的总容量包含主持人。 */
export function workerLimit(mode: TaskMode, host = false) {
  if (mode === "single") return 1;
  return mode === "swarm" ? rosterLimit - Number(host) : 9;
}

export function teamLabel(task: WorkTask) {
  if (task.mode === "single") return tr("独立完成");
  return task.teamName ?? tr("临时组队");
}

/** 按工作成员计规模。主持人额外占用一个并发名额，不挤掉已选的工作成员。 */
export function collaboration(mode: TaskMode, count: number, choice?: boolean) {
  const host =
    mode !== "single" &&
    mode !== "brainstorm" &&
    (choice ?? (mode === "swarm" && count >= 10 && count < rosterLimit));
  return {
    host,
    total: count + Number(host && count > 0),
    needsSwarm: mode !== "swarm" && count > workerLimit(mode),
  };
}

/** 每个副本有独立身份。以名字加编号，跳过已有名称和手动改名留下的空隙。 */
export function addCopies(roster: Member[], source: Member, count: number, prefix: string) {
  if (!Number.isInteger(count) || count < 1 || count > rosterLimit - roster.length) return roster;
  const names = new Set(roster.map((m) => m.name));
  const stem = Array.from(prefix.trim() || source.name)
    .slice(0, 36)
    .join("");
  const next = [...roster];
  let index = 1;
  for (let i = 0; i < count; i++) {
    while (names.has(`${stem} ${index}`)) index++;
    const name = `${stem} ${index++}`;
    names.add(name);
    next.push({ ...structuredClone(source), id: crypto.randomUUID(), name });
  }
  return next;
}

export function isActive(run: ChatRun) {
  return run.status === "running" || run.status === "cancelling";
}

/** 运行状态只用于标明谁还在线。是否认可取决于方案工具的明确记录。 */
export function discussionProgress(task: WorkTask, root: ChatRun, peers: ChatRun[]) {
  const members = new Map([[root.sessionId, root]]);
  for (const run of peers) {
    if (run.peer?.rootRun === root.id) members.set(run.sessionId, run);
  }
  const runs = Array.from(members.values());
  const joined = new Set(runs.map((r) => r.member.id));
  const missing = task.startMembers.filter((id) => !joined.has(id)).length;
  const active = runs.filter(isActive);
  const completed = runs.filter((r) => r.status === "completed").length;
  const total = runs.length + missing;
  return {
    runs,
    total,
    completed,
    active,
    online: active.some((r) => r.status === "running"),
    finished: completed === total && task.startMembers.length > 0,
  };
}

export function approvedPlan(
  plan: TeamPlan | undefined,
  progress: ReturnType<typeof discussionProgress> | null,
) {
  if (
    !progress ||
    plan?.advisory ||
    !plan?.unanimous ||
    !plan.id ||
    !plan.text ||
    plan.members.length !== progress.total ||
    progress.runs.length !== progress.total ||
    !progress.runs.every(
      (r) => r.status === "completed" || (r.status === "paused" && r.reviewPause),
    ) ||
    !plan.members.every((m) => m.agreed && !m.objection)
  )
    return;
  return { id: plan.id, text: plan.text };
}

export type Production = Extract<Command, { type: "confirmProduction" }>;

/** 制作只使用全员认可的正文，沿用原名单和团队预设，不复制讨论阶段的临时指令。 */
export function productionDraft(
  session: Session,
  task: WorkTask,
  runId: string,
  proposal: { id: number; text: string },
): Production {
  const id = crypto.randomUUID();
  const members = [...session.members, ...task.collaborators].map((member) => ({
    ...member,
    permission: task.startMembers.includes(member.id)
      ? ("workspace" as const)
      : ("readOnly" as const),
  }));
  return {
    type: "confirmProduction",
    proposal: proposal.id,
    discussion: { sessionId: session.id, runId },
    session: {
      id,
      title: tr("{0} · 制作", Array.from(session.title).slice(0, 115).join("")),
      projectId: session.projectId,
      members: members.slice(0, 1),
      archived: false,
    },
    task: {
      sessionId: id,
      hostId: task.hostId,
      mode: "create",
      teamName: task.teamName,
      goal: proposal.text,
      collaborators: members.slice(1),
      startMembers: task.startMembers,
      preset: task.preset,
      prompts: { shared: { mode: "append", text: "" }, members: {} },
    },
  };
}
