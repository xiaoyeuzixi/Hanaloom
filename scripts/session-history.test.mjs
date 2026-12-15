import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import english from "../app/src/en.json" with { type: "json" };
import {
  activeMembers,
  agentLabel,
  assignment,
  buildNetwork,
  exchange,
  signalGroups,
} from "../app/src/features/chat/agentMap.ts";
import {
  batchEnd,
  fit,
  pan,
  panoramaLayout,
  project,
  recentBatch,
  routesFor,
  zoom,
} from "../app/src/features/chat/panorama.ts";
import { failedToolStep } from "../app/src/features/chat/toolReceipt.ts";
import { usageTime } from "../app/src/features/chat/usageTime.ts";
import {
  groupHistory,
  historyNameMatches,
  sessionGroups,
} from "../app/src/features/library/sessionHistory.ts";
import { releaseNotes } from "../app/src/features/settings/releaseNotes.ts";
import {
  addCopies,
  approvedPlan,
  collaboration,
  discussionProgress,
  productionDraft,
  taskModeIds,
  taskModes,
  teamLabel,
  workerLimit,
} from "../app/src/features/team/taskModes.ts";
import { closeTabs } from "../app/src/features/workspace/documentTabs.ts";
import { localLinkPath } from "../app/src/features/workspace/localPath.ts";
import { dateFormat, setLocale, subscribeLocale, systemLocale, tr } from "../app/src/i18n.ts";
import { nativeText } from "../app/src/nativeText.ts";
import { migratePreferences } from "../app/src/state/localDraft.ts";

test("更新内容按标明的语言显示，未分段、空白或单语说明不会误判", () => {
  const notes = "## 简体中文\r\n支持 Git 和 MCP。\r\n\r\n## English\r\nGit and MCP are supported.";
  assert.equal(releaseNotes(notes, "zh-CN"), "支持 Git 和 MCP。");
  assert.equal(releaseNotes(notes, "en"), "Git and MCP are supported.");
  assert.equal(releaseNotes("## English\nNew\n## 简体中文\n新版", "en"), "New");
  assert.equal(releaseNotes("## 简体中文\n内容\n## English\n", "en"), "内容");
  const mixed = "改进 Git 体验\n\nUse Ctrl+Enter.\n<em>原文</em>";
  assert.equal(releaseNotes(mixed, "en"), mixed);
  assert.equal(releaseNotes(" \n ", "en"), "");
  assert.equal(releaseNotes(null, "zh-CN"), "");
});

test("升级保留旧草稿和附件，跳过未知键，不覆盖已有内容", () => {
  const data = {
    "hanabi.draft.chat": "草稿 Keep this text 123",
    "hanabi.draft.chat.files": '[{"imageId":"example"}]',
    "hanabi.usage-tour.seen": "yes",
    "hanabi.workspace.width": "450",
    "hanaloom.workspace.width": "520",
    "hanabi.other": "untouched",
  };
  const storage = Object.assign(data, {
    getItem(key) {
      return data[key] ?? null;
    },
    setItem(key, value) {
      data[key] = value;
    },
    removeItem(key) {
      delete data[key];
    },
  });
  migratePreferences(storage);
  migratePreferences(storage);
  assert.equal(data["hanaloom.draft.chat"], "草稿 Keep this text 123");
  assert.equal(data["hanaloom.draft.chat.files"], '[{"imageId":"example"}]');
  assert.equal(data["hanaloom.usage-tour.seen"], "yes");
  assert.equal(data["hanaloom.workspace.width"], "520");
  assert.equal(data["hanabi.other"], "untouched");
  assert.equal(data["hanabi.draft.chat"], undefined);
});

test("中英文切换会更新任务名、日期和状态，保留文件名和用户输入", () => {
  const month = dateFormat({ month: "long", timeZone: "UTC" });
  const date = new Date("2026-04-02T00:00:00Z");
  const original = "正在创作失败 · 记录 {0} $&";
  let changes = 0;
  const off = subscribeLocale(() => changes++);
  try {
    assert.equal(month.format(date), "四月");
    for (const tag of ["zh", "zh-TW", "zh_Hant", "ZH-cn"]) assert.equal(systemLocale(tag), "zh-CN");
    for (const tag of ["en-US", "ja", "de-DE"]) assert.equal(systemLocale(tag), "en");
    setLocale("en");
    setLocale("en");
    assert.equal(changes, 1);
    assert.equal(month.format(date), "April");
    assert.equal(taskModes.brainstorm.label, "Brainstorm");
    assert.equal(usageTime(501), "Under 1 second");
    assert.equal(
      tr("已保存 {0}", original),
      english["已保存 {0}"].replace("{0}", () => original),
    );
    assert.equal(nativeText(original), original);
    assert.equal(nativeText("正在执行本地命令"), "Run local command");
    assert.equal(
      nativeText("执行本地命令失败；等待 Agent 下一步…"),
      "Run local command · Failed · Waiting for the agent…",
    );
    assert.equal(
      nativeText("无法读取图片 中秋.png，请重新选择。"),
      "Couldn’t read image 中秋.png. Choose it again.",
    );
    setLocale("zh-CN");
    assert.equal(taskModes.brainstorm.label, "头脑风暴");
    assert.equal(nativeText("正在执行本地命令"), "正在执行本地命令");
    assert.equal(changes, 2);
  } finally {
    off();
    setLocale("zh-CN");
  }
});

test("英文文案保留所有占位符，两份使用指南的章节数量相同", () => {
  const slots = (value) => (value.match(/\{\d+\}/g) ?? []).sort();
  for (const [source, translated] of Object.entries(english)) {
    assert.ok(translated.trim(), source);
    assert.deepEqual(slots(translated), slots(source), source);
  }
  const count = (suffix) =>
    readFileSync(
      new URL(`../app/src/features/window/usage-guide${suffix}.md`, import.meta.url),
      "utf8",
    ).split(/^## /m).length - 1;
  assert.ok(count("") > 0);
  assert.equal(count(".en"), count(""));
});

test("会话耗时区分缺失和零，超过一天时保留总小时数", () => {
  assert.equal(usageTime(null), "未记录");
  assert.equal(usageTime(0), "00:00:00");
  assert.equal(usageTime(343), "不到 1 秒");
  assert.equal(usageTime(8484307), "02:21:24");
  assert.equal(usageTime(90060000), "25:01:00");
});

test("全员结束发言不代表认可，过期、停止、失败、异议和缺席都不能提前制作", () => {
  const task = { startMembers: ["a", "b"] };
  const root = { id: "second", sessionId: "original", member: { id: "a" }, status: "completed" };
  const peer = {
    sessionId: "bob",
    member: { id: "b" },
    status: "completed",
    peer: { rootRun: "second" },
  };
  const previous = { ...peer, peer: { rootRun: "first" } };
  assert.equal(discussionProgress(task, root, [previous]).finished, false);
  for (const status of ["running", "cancelling", "cancelled", "failed", "interrupted", "paused"]) {
    const state = discussionProgress(task, root, [previous, { ...peer, status }]);
    assert.equal(state.completed, 1);
    assert.equal(state.total, 2);
    assert.equal(state.finished, false);
    assert.equal(state.active.length, ["running", "cancelling"].includes(status) ? 1 : 0);
    assert.equal(state.online, status === "running");
    assert.equal(discussionProgress(task, { ...root, status }, [peer]).finished, false);
  }
  const settled = discussionProgress(task, root, [peer, peer, previous]);
  assert.equal(settled.finished, true);
  const plan = {
    id: 23,
    text: "修订方案",
    unanimous: true,
    members: [{ agreed: true }, { agreed: true }],
  };
  assert.equal(approvedPlan(undefined, settled), undefined);
  assert.equal(approvedPlan({ ...plan, unanimous: false }, settled), undefined);
  assert.equal(approvedPlan({ ...plan, members: [{ agreed: true }] }, settled), undefined);
  assert.equal(
    approvedPlan({ ...plan, members: [{ agreed: true }, { objection: "时长不对" }] }, settled),
    undefined,
  );
  assert.equal(
    approvedPlan(plan, discussionProgress(task, root, [{ ...peer, status: "running" }])),
    undefined,
  );
  assert.deepEqual(approvedPlan(plan, settled), { id: 23, text: "修订方案" });
  const afterExit = discussionProgress(task, root, [
    { ...peer, status: "paused", reviewPause: "已认可，退出超时" },
  ]);
  assert.deepEqual(approvedPlan(plan, afterExit), { id: 23, text: "修订方案" });
  assert.equal(approvedPlan({ ...plan, unanimous: false }, afterExit), undefined);
  for (const status of ["paused", "failed", "interrupted", "cancelled", "cancelling"]) {
    assert.equal(
      approvedPlan(plan, discussionProgress(task, root, [{ ...peer, status }])),
      undefined,
    );
  }
});

test("制作只带入全员审阅的原文、原名单和团队预设，讨论和临时提示词不被修改", () => {
  const person = (id) => ({ id, permission: "readOnly", prompt: "角色分工" });
  const session = { id: "root", title: "短片", projectId: "project", members: [person("a")] };
  const task = {
    mode: "discussThenBuild",
    startMembers: ["a", "b"],
    collaborators: [person("b"), person("c")],
    preset: { shared: "团队预设", modes: {} },
    prompts: { shared: { text: "临时只读" } },
  };
  const draft = productionDraft(session, task, "second", { id: 23, text: "例".repeat(20000) });
  assert.equal(draft.proposal, 23);
  assert.equal(draft.task.goal.length, 20000);
  assert.equal(draft.type, "confirmProduction");
  assert.equal(draft.task.mode, "create");
  assert.deepEqual(draft.discussion, { sessionId: "root", runId: "second" });
  assert.notEqual(draft.session.id, session.id);
  assert.equal(draft.task.sessionId, draft.session.id);
  assert.equal(draft.session.projectId, session.projectId);
  assert.deepEqual(draft.task.startMembers, task.startMembers);
  assert.deepEqual(draft.task.preset, task.preset);
  assert.equal(draft.task.prompts.shared.text, "");
  assert.deepEqual(
    [...draft.session.members, ...draft.task.collaborators].map((m) => m.permission),
    ["workspace", "workspace", "readOnly"],
  );
  assert.equal(session.members[0].permission, "readOnly");
  assert.equal(task.collaborators[0].permission, "readOnly");
});

test("确认制作沿用独立主持人的模型、职责和团队预设，清除仅用于讨论的提示", () => {
  const host = {
    id: "chair",
    name: "协作负责人",
    prompt: "协调接口并汇总",
    permission: "readOnly",
    model: { providerId: "local", modelId: "independent" },
    bindings: ["review"],
  };
  const session = { id: "s", title: "讨论", projectId: "p", members: [host] };
  const task = {
    mode: "discussThenBuild",
    hostId: host.id,
    startMembers: [host.id, "worker"],
    collaborators: [{ id: "worker", prompt: "绘制地图", permission: "readOnly" }],
    preset: { shared: "团队预设", modes: { chair: "append" } },
    prompts: { shared: { text: "" }, members: { chair: { text: "仅作评议" } } },
  };
  const draft = productionDraft(session, task, "root", { id: 4, text: "制作方案" });
  assert.equal(draft.task.hostId, host.id);
  assert.deepEqual(draft.session.members, [{ ...host, permission: "workspace" }]);
  assert.deepEqual(draft.task.startMembers, [host.id, "worker"]);
  assert.deepEqual(draft.task.preset, task.preset);
  assert.deepEqual(draft.task.prompts.members, {});
  assert.equal(draft.task.collaborators[0].prompt, "绘制地图");
  assert.equal(host.permission, "readOnly");
  assert.equal(task.prompts.members.chair.text, "仅作评议");
});

test("只统计工具失败回执，保留串行、并行和中断前的记录", () => {
  const step = (detail, kind = "tool") => ({ detail, kind });
  const failures = [
    step("执行本地命令失败 · 退出码 1；等待 Agent 下一步…"),
    step("运行脚本失败 · 退出码 1 · PowerShell 语法错误；还有 2 项工具在执行"),
    step("Read失败；还有 1 项工具在执行"),
    step("启动 Microsoft Edge失败 · Windows 异常退出码 0x80000003；等待 Agent 下一步…"),
    step("MCP 报告错误 · query"),
    step("pwsh失败 · 命令被中断；等待 Agent 下一步…"),
  ];
  const other = [
    step("正在调用 Read · 失败"),
    step("Read · 失败 · 执行成功；等待 Agent 下一步…"),
    step("Read · 失败 · 步骤结束；还有 1 项工具在执行"),
    step("MCP 已返回 · 失败"),
    step("正在调用 读取失败；等待 Agent 下一步…"),
    step("没有失败记录"),
    step(failures[0].detail, "summary"),
    step(failures[1].detail, "progress"),
    step("运行失败", "finished"),
  ];
  assert.deepEqual([...failures, ...other].filter(failedToolStep), failures);
});

const graphRun = (id, parent = "0", status = "running") => ({
  id,
  sessionId: id,
  status,
  member: { name: "助手", runtime: "codex" },
  peer: id === "0" ? undefined : { parentRun: parent },
});

test("协作图以本次公开分工为准，区分同角色，原姓名和交付路径可查", () => {
  const peer = graphRun("1", null);
  peer.member.name = "成员 2";
  const graph = buildNetwork(graphRun("0"), [peer, graphRun("2", null)], [], String, {
    0: "集成｜index.html",
    1: "画面｜scene.js",
    2: "画面 | skyline.js",
    3: "其他任务",
  });
  assert.deepEqual(
    graph.members.map((a) => a.name),
    ["集成", "画面", "画面 2"],
  );
  assert.equal(graph.forRun("1").identity, "成员 2");
  assert.equal(graph.forRun("2").duty, "skyline.js");
  assert.equal(agentLabel(graph.forRun("1")), "画面 · 成员 2 · codex · scene.js");
  assert.equal(peer.member.name, "成员 2");
  assert.deepEqual(assignment(""), {});
  assert.deepEqual(assignment("直接负责所有关键帧与背景绘制的实现"), {
    duty: "直接负责所有关键帧与背景绘制的实现",
  });
});

test("平级成员无调用线，等待、消息与结果来自真实交互", () => {
  const graph = buildNetwork(
    graphRun("0"),
    [graphRun("1", null), graphRun("2", null)],
    [
      { runId: "2", targetRun: "1" },
      { runId: "0", targetRun: null },
    ],
    String,
  );
  assert.deepEqual(graph.calls, []);
  assert.equal(graph.forRun("1").parent, undefined);
  assert.equal(graph.forRun("1").name, "codex 2");
  assert.deepEqual([graph.counts.waiting, graph.counts.working], [2, 1]);
  assert.deepEqual(graph.forRun("2").waitingFor, ["1"]);
  const events = [
    { sourceRun: "1", targetRun: "2", kind: "message", sequence: 1 },
    { sourceRun: "1", targetRun: "2", kind: "message", sequence: 2 },
    { sourceRun: "2", targetRun: "1", kind: "result", sequence: 3 },
  ];
  assert.deepEqual(
    routesFor(graph, events).map((r) => [r.from, r.to, r.count, r.event.kind]),
    [
      [1, 2, 2, "message"],
      [2, 1, 1, "result"],
    ],
  );
  assert.equal(exchange(graph, events[2]).reverse, true);
  assert.equal(exchange(graph, events[0]).reverse, false);
  assert.deepEqual(activeMembers(graph, events).get("2"), { sent: 1, read: 2 });
  assert.equal(routesFor(graph, []).length, 0);
});

test("平级、分支和长链在全景中一人一席，所有真实双向信号都可见", () => {
  for (const count of [4, 30, 100, 400])
    for (const shape of ["flat", "tree", "chain"]) {
      const peers = Array.from({ length: count - 1 }, (_, i) =>
        graphRun(
          String(i + 1),
          String(shape === "flat" ? 0 : shape === "tree" ? Math.floor(i / 5) : i),
        ),
      );
      const graph = buildNetwork(graphRun("0"), peers, [], String);
      const events = peers.map((r, i) => ({
        sourceRun: r.peer.parentRun,
        targetRun: r.id,
        kind: "start",
        sequence: i + 1,
      }));
      const routes = routesFor(graph, events);
      assert.equal(graph.members.length, count);
      assert.equal(routes.length, count - 1);
      assert.equal(activeMembers(graph, events).size, count);
      for (const route of routes) {
        assert.equal(graph.members[route.from].id, route.event.sourceRun);
        assert.equal(graph.members[route.to].id, route.event.targetRun);
      }
      const refresh = buildNetwork(
        graphRun("0"),
        peers.map((r) => ({ ...r, status: "completed" })),
        [],
        String,
      );
      assert.deepEqual(
        refresh.members.map((a) => a.id),
        graph.members.map((a) => a.id),
      );
      assert.equal(
        routesFor(graph, [
          { sourceRun: "1", targetRun: "1" },
          { sourceRun: "missing", targetRun: "1" },
        ]).length,
        0,
      );
    }
});

test("连续同向动作在侧栏折叠，公开消息、不同方向及各次回执独立保留", () => {
  const events = ["result", "result", "message", "result"].map((kind, i) => ({
    kind,
    sourceRun: "1",
    targetRun: "2",
    sequence: i + 1,
  }));
  const combined = signalGroups(events);
  assert.deepEqual(
    combined.map((g) => [g.first, g.event.sequence, g.count]),
    [
      [1, 2, 2],
      [3, 3, 1],
      [4, 4, 1],
    ],
  );
  assert.equal(events.length, 4);
});

test("任务人数按工作成员显示，集群主持人占用一个总名额", () => {
  assert.deepEqual(
    taskModeIds.map((mode) => workerLimit(mode)),
    [9, 9, 9, 9, 400, 1],
  );
  assert.equal(workerLimit("swarm", true), 399);
  assert.equal(collaboration("brainstorm", 9, true).host, false);
  assert.equal(collaboration("single", 1, true).host, false);
  for (const mode of ["create", "discussPlan", "discussThenBuild"]) {
    assert.deepEqual(collaboration(mode, 9, true), { host: true, total: 10, needsSwarm: false });
    assert.equal(collaboration(mode, 10, false).needsSwarm, true);
  }
  assert.equal(collaboration("swarm", 399).total, 400);
  assert.equal(collaboration("swarm", 400).total, 400);
  assert.equal(collaboration("swarm", 400, true).total, 401);
});

test("六类任务、临时组队与批量成员配置各自独立", () => {
  assert.deepEqual(taskModeIds, [
    "brainstorm",
    "discussPlan",
    "discussThenBuild",
    "create",
    "swarm",
    "single",
  ]);
  assert.deepEqual(
    taskModeIds.filter((k) => taskModes[k].readOnly),
    ["brainstorm", "discussPlan", "discussThenBuild"],
  );
  assert.match(taskModes.brainstorm.purpose, /多种创意/);
  assert.match(taskModes.discussPlan.daily, /旅行规划/);
  assert.doesNotMatch(taskModes.brainstorm.daily, /旅行规划/);
  assert.match(taskModes.discussPlan.coding, /架构评审/);
  assert.equal(teamLabel({ mode: "single" }), "独立完成");
  assert.equal(teamLabel({ mode: "swarm" }), "临时组队");
  const source = { name: "成员 1", id: "1", bindings: [{ id: "extension" }] };
  const all = addCopies([source], source, 399, "成员");
  assert.equal(all.length, 400);
  assert.equal(new Set(all.map((m) => m.name)).size, 400);
  assert.equal(new Set(all.map((m) => m.id)).size, 400);
  all[1].bindings[0].id = "new";
  assert.equal(all[2].bindings[0].id, "extension");
  assert.equal(addCopies(all, source, 1, "成员"), all);
});

test("四百人以内全员适应同一画面、没有坐标重叠，消息不改变座位", () => {
  for (const [w, h] of [
    [280, 231],
    [426, 315],
    [518, 402],
    [740, 510],
    [1320, 700],
  ]) {
    for (const n of [3, 4, 9, 10, 15, 30, 99, 100, 101, 399, 400]) {
      const { points, step } = panoramaLayout(n, w, h);
      assert.equal(points.length, n);
      for (const [i, p] of points.entries()) {
        assert.ok(
          p.x >= step * 0.34 &&
            p.x <= w - step * 0.34 &&
            p.y >= step * 0.34 &&
            p.y <= h - step * 0.34,
        );
        for (let j = 0; j < i; j++)
          assert.ok(Math.hypot(p.x - points[j].x, p.y - points[j].y) >= step * 0.7);
      }
      assert.deepEqual(panoramaLayout(n, w, h).points, points);
    }
  }
  assert.deepEqual(panoramaLayout(0, 0, 0).points, []);
});

test("围绕指针缩放、拖动边界与一键全景", () => {
  const p = { x: 273, y: 319 };
  const v = zoom(fit, 2, 273 / 700 - 0.5, 319 / 420 - 0.5);
  const q = project(p, v, 700, 420);
  assert.ok(Math.hypot(q.x - p.x, q.y - p.y) < 1e-5);
  assert.equal(zoom(v, 200).scale, 8);
  assert.equal(zoom(v, 0.001).scale, 0.5);
  const moved = pan(v, 1e6, -1e6);
  assert.ok(moved.x < 1 && moved.y > -1);
  assert.deepEqual(project(p, fit, 700, 420), p);
});

test("同期回放按真实时间分批，毫秒相同的群聊回执不会截断，跨空闲段不补造信号", () => {
  const events = [...Array(401).fill(0), 2999, 3000, 3100, 150000].map((ms, i) => ({
    sequence: i + 1,
    at: new Date(ms).toISOString(),
    sourceRun: "0",
    targetRun: "1",
    kind: "message",
    post: 1,
  }));
  assert.equal(batchEnd(events, 0), 401);
  assert.equal(batchEnd(events, 402), 403);
  assert.equal(batchEnd(events, 404), 404);
  assert.equal(recentBatch(events, 401).length, 402);
  assert.equal(recentBatch(events).length, 1);
  assert.deepEqual(recentBatch([]), []);
  assert.equal(signalGroups(events).length, events.length);
  const replay = [];
  for (let i = 0; i < events.length; ) {
    const end = batchEnd(events, i);
    replay.push(...events.slice(i, end + 1));
    i = end + 1;
  }
  assert.deepEqual(replay, events);
});

test("后台标签关闭、右侧、其他和全部只作用于当前目录与页签，置顶入口独立保留", () => {
  const tabs = ["a", "b", "c", "d", "e", "f"].map((id, i) => ({
    id,
    section: i === 4 ? "变更" : "文件",
    root: i === 5 ? "other" : "project",
    path: id,
  }));
  const state = { tabs, selected: { 文件: "c", 变更: "e" }, pinned: [tabs[0]] };
  const ids = (s) => s.tabs.map((t) => t.id).join("");
  assert.equal(closeTabs(state, "a", "one").selected.文件, "c");
  assert.equal(closeTabs(state, "c", "one").selected.文件, "d");
  assert.equal(ids(closeTabs(state, "b", "right")), "abef");
  assert.equal(closeTabs(state, "b", "right").selected.文件, "b");
  assert.equal(ids(closeTabs(state, "d", "others")), "def");
  assert.equal(closeTabs(state, "d", "others").selected.文件, "d");
  const all = closeTabs(state, "a", "all");
  assert.equal(ids(all), "ef");
  assert.equal(all.selected.文件, undefined);
  assert.equal(all.selected.变更, "e");
  assert.equal(all.pinned[0].id, "a");
  assert.equal(closeTabs(state, "gone", "all"), state);
});

test("刷新覆盖重复状态，停止、中断、失败和取消中分别统计", () => {
  const runs = ["running", "cancelled", "failed", "cancelling", "interrupted"].map((status, i) =>
    graphRun(String(i + 1), "0", status),
  );
  const info = buildNetwork(graphRun("0"), [...runs, graphRun("1", "0", "completed")], [], String);
  assert.equal(info.members.length, 6);
  assert.deepEqual(info.counts, {
    working: 1,
    waiting: 0,
    done: 1,
    error: 2,
    stopping: 1,
    stopped: 1,
  });
  assert.equal(info.forRun("1").run.status, "completed");
});

test("父运行暂未加载或关系损坏时每条可见一次，深层协作不会溢出调用栈", () => {
  const links = [
    graphRun("a", "b"),
    graphRun("b", "a"),
    graphRun("c", "missing"),
    graphRun("d", "d"),
  ];
  const graph = buildNetwork(graphRun("0"), links, [], String);
  assert.deepEqual(graph.members.map((member) => member.id).sort(), ["0", "a", "b", "c", "d"]);
  const many = Array.from({ length: 12000 }, (_, i) => graphRun(String(i + 1), String(i)));
  const deep = buildNetwork(graphRun("0"), many, [], String).members;
  assert.equal(deep.at(-1).id, "12000");
  assert.equal(deep[1].parent, "0");
  assert.equal(new Set(deep.map((a) => a.id)).size, 12001);
});

function fixture() {
  const session = (id, projectId, archived = false) => ({
    id,
    projectId,
    archived,
    title: `会话 ${id}`,
    members: [{ name: "小助手", runtime: "codex" }],
  });
  return {
    projects: [{ id: "a", name: "示例", path: "demo" }],
    archivedProjects: [{ id: "b", name: "旧项目", path: "archive" }],
    sessions: [
      session("first", "a"),
      session("last", "a"),
      session("hidden", "b"),
      session("old", "a", true),
      session("scratch", ""),
      session("imported", "missing"),
    ],
  };
}

test("普通会话和归档会话互斥，恢复项目不影响独立归档的会话", () => {
  const data = fixture();
  const ids = (archived) =>
    groupHistory(data, archived).flatMap((g) => g.items.map((i) => i.session.id));
  assert.deepEqual(ids(false), ["imported", "scratch", "last", "first"]);
  assert.deepEqual(ids(true), ["old", "hidden"]);
  assert.equal(groupHistory(data, true)[0].items[1].project, "旧项目");
  data.projects.push(data.archivedProjects.pop());
  assert.deepEqual(ids(true), ["old"]);
  assert.deepEqual(ids(false), ["imported", "scratch", "hidden", "last", "first"]);
});

test("项目侧栏保留最近顺序、无项目会话和未匹配的导入记录", () => {
  const data = fixture();
  const groups = sessionGroups(data.projects, data.sessions, data.archivedProjects);
  assert.deepEqual(
    groups.map((g) => [g.id, g.sessions.map((s) => s.id)]),
    [
      ["a", ["last", "first"]],
      ["", ["imported", "scratch"]],
    ],
  );
  assert.equal(data.sessions[0].id, "first");
});

test("搜索匹配会话标题、项目、Agent 名称与工具", () => {
  const item = groupHistory(fixture(), false)[0].items.at(-1);
  for (const query of ["first", "示例", "助手", "codex"])
    assert.equal(historyNameMatches(item, query), true);
  assert.equal(historyNameMatches(item, "没有这个词"), false);
});

test("本地链接兼容 Windows 路径、相对引用、行号和编码，拒绝跨项目及远程地址", () => {
  const link = (url, base) => localLinkPath(url, "D:\\My Project", base);
  assert.equal(link("d:/My%20Project/app/index.html#L17"), "app/index.html");
  assert.equal(localLinkPath("D:/资料/index.html", "\\\\?\\D:\\资料"), "index.html");
  assert.equal(link("file:///D:/My%20Project/test.ts:10:3"), "test.ts");
  assert.equal(link("/D:/my%20project/%E7%AC%94%E8%AE%B0.md"), "笔记.md");
  assert.equal(link("../index.html", "docs/guide"), "docs/index.html");
  assert.equal(link("src\\foo.ts:22"), "src/foo.ts");
  for (const url of [
    "D:/My Project 2/file",
    "%2e%2e/secret",
    "//server/share",
    "https://example.org",
    "file:///C:/other",
    "javascript:alert(1)",
    "#message-1",
    "C:\\tmp\\doc.md",
    "%%%",
    "%00",
  ])
    assert.equal(link(url), undefined, url);
});
