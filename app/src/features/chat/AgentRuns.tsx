import { invoke } from "@tauri-apps/api/core";
import {
  Activity,
  ArrowLeft,
  ArrowRight,
  ChevronRight,
  Maximize2,
  Minimize2,
  Pause,
  Play,
  RotateCcw,
  Search,
  Square,
  X,
} from "lucide-react";
import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import { Modal } from "../../components/Modal";
import type { AgentSignal, ChatRun } from "../../generated/contracts";
import { dateFormat, tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { useIntegrations } from "../../state/integrations";
import { errorMessage } from "../../state/useApplication";
import { ReviewContext } from "../workspace/TurnChanges";
import {
  type Agent,
  type AgentNetwork,
  agentLabel,
  buildNetwork,
  type Phase,
  phaseText,
  signalGroups,
} from "./agentMap";
import { FlowCanvas, signalName } from "./FlowCanvas";
import { FlowPanorama } from "./FlowPanorama";
import { MemberDetails } from "./MemberDetails";
import { batchEnd, recentBatch } from "./panorama";
import { useAgentFlow } from "./useAgentFlow";
import "./flow.css";

const time = dateFormat({
  hour12: false,
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});
const busy = (run: ChatRun) => run.status === "running" || run.status === "cancelling";

export function RunButton({
  root,
  peers,
  open,
}: {
  root: ChatRun;
  peers: ChatRun[];
  open: () => void;
}) {
  const agents = [...new Map([root, ...peers].map((r) => [r.sessionId, r])).values()];
  const active = agents.filter(busy).length;
  const tools = [...new Map(agents.map((r) => [r.member.runtime, r])).values()];
  const failed = agents.filter((r) => r.status === "failed" || r.status === "interrupted").length;
  return (
    <button
      type="button"
      className="agent-summary"
      data-active={!!active}
      onClick={open}
      aria-haspopup="dialog"
      aria-label={peers.length ? tr("查看运行 · {0} 个 Agent", agents.length) : tr("查看运行过程")}
    >
      {peers.length ? (
        <span className="agent-stack" aria-hidden="true">
          {tools.slice(0, 3).map((r) => (
            <span key={r.member.runtime}>
              <AgentIcon runtime={r.member.runtime} size={15} />
            </span>
          ))}
        </span>
      ) : (
        <Activity size={14} aria-hidden="true" />
      )}
      <strong>{peers.length ? tr("团队协作") : tr("运行")}</strong>
      {peers.length > 0 && (
        <span>
          {agents.length} {tr("个 Agent")}
        </span>
      )}
      {active > 0 && (
        <span className="summary-live">
          {peers.length ? tr("{0} 运行中", active) : tr("进行中")}
        </span>
      )}
      {failed > 0 && (
        <span className="summary-error">
          {failed} {tr("异常")}
        </span>
      )}
      {!active && agents.some((r) => r.status === "paused") && <span>{tr("讨论已暂停")}</span>}
      <ChevronRight size={13} aria-hidden="true" />
    </button>
  );
}

function SignalRow({ event, network }: { event: AgentSignal; network: AgentNetwork }) {
  const source = network.forRun(event.sourceRun),
    target = network.forRun(event.targetRun);
  const end = (a?: Agent) =>
    a ? (
      <span className="flow-end" title={agentLabel(a)}>
        <AgentIcon runtime={a.run.member.runtime} size={17} />
        <span>
          <strong>{a.name}</strong>
        </span>
      </span>
    ) : (
      <span>{tr("加载中")}</span>
    );
  return (
    <span className="flow-pair" data-kind={event.kind}>
      {end(source)}
      <ArrowRight size={16} aria-label={tr("发送给")} strokeWidth={1.8} />
      {end(target)}
    </span>
  );
}

function actionText(event: AgentSignal) {
  return event.post ? tr("群聊已读") : signalName[event.kind];
}

/** 主会话与回放共用真实的收发方向、成员和消息。 */
export function TeamStage({
  covered,
  root,
  peers,
  open,
}: {
  root: ChatRun;
  peers: ChatRun[];
  open: () => void;
  covered?: boolean;
}) {
  const flow = useAgentFlow(root, peers, covered ? "covered" : "inline");
  const { runtimeName } = useIntegrations();
  const network = useMemo(
    () => buildNetwork(root, peers, flow.waiting, runtimeName, flow.roles),
    [root, peers, flow.waiting, runtimeName, flow.roles],
  );
  const panorama = network.members.length > 9;
  const batch = useMemo(
    () => (flow.pulses.length ? flow.pulses : recentBatch(flow.signals)),
    [flow.pulses, flow.signals],
  );
  const latest = flow.signals.at(-1);
  const active = network.members.some((a) => busy(a.run));
  return (
    <section
      className="team-stage flow-stage"
      aria-label={tr("协作现场")}
      data-dense={network.members.length > 4}
      data-panorama={panorama}
    >
      <div className="team-stage-top">
        <strong>{tr("团队协作")}</strong>
        <span>
          {network.members.length} {tr("人")}
        </span>
        <button type="button" onClick={open} aria-haspopup="dialog">
          {active ? tr("查看现场") : tr("交互回放")} <Maximize2 size={13} />
        </button>
      </div>
      {panorama ? (
        <FlowPanorama
          compact
          network={network}
          batch={batch}
          moving={!!flow.pulses.length}
          paused={!!covered || !flow.pulses.length}
          onChoose={open}
        />
      ) : (
        <FlowCanvas
          network={network}
          event={latest}
          pulses={flow.pulses}
          paused={!!covered || (!active && !flow.pulses.length)}
          onChoose={open}
        />
      )}
      <button type="button" className="team-stage-caption" onClick={open}>
        {latest ? (
          <>
            <span>
              {actionText(latest)} · {time.format(new Date(latest.at))}
            </span>
            <span>
              {flow.signals.length}
              {flow.more ? "+" : ""} {tr("次交互")}
            </span>
          </>
        ) : (
          <span>{flow.error || (active ? tr("等待成员首次交互") : tr("暂无成员交互"))}</span>
        )}
        <ChevronRight size={15} />
      </button>
    </section>
  );
}

type PlayState = {
  events: AgentSignal[];
  index: number;
  start?: number;
  playing: boolean;
  ended?: boolean;
};
const phaseOrder: Phase[] = ["working", "waiting", "done", "error", "stopped", "stopping"];

export function AgentRuns({
  root,
  peers,
  close,
  autoPlay,
}: {
  root: ChatRun;
  peers: ChatRun[];
  close: () => void;
  autoPlay?: boolean;
}) {
  const flow = useAgentFlow(root, peers);
  const { runtimeName } = useIntegrations();
  return (
    <FlowView
      root={root}
      peers={peers}
      close={close}
      runtimeName={runtimeName}
      flow={flow}
      autoPlay={autoPlay}
    />
  );
}

export function FlowView({
  root,
  peers,
  close,
  flow,
  runtimeName,
  autoPlay,
}: {
  root: ChatRun;
  peers: ChatRun[];
  close: () => void;
  flow: ReturnType<typeof useAgentFlow>;
  runtimeName: (runtime: string) => string;
  autoPlay?: boolean;
}) {
  const network = useMemo(
    () => buildNetwork(root, peers, flow.waiting, runtimeName, flow.roles),
    [root, peers, flow.waiting, runtimeName, flow.roles],
  );
  const [overview, setOverview] = useState<boolean>();
  const panorama = overview ?? network.members.length > 9;
  const [selected, select] = useState<string>();
  const [filter, filterBy] = useState<Phase>();
  const [list, showList] = useState(false);
  const [query, search] = useState("");
  const [inspect, showDetails] = useState<ChatRun>();
  const [stopError, setStopError] = useState("");
  const [replay, play] = useState<PlayState>();
  const [wide, expand] = useState(false);
  const [pendingReplay, requestReplay] = useState(!!autoPlay);
  const [eventLimit, showMore] = useState(40);
  const [memberLimit, showMembers] = useState(50);
  const rail = useRef<HTMLDivElement>(null);
  const returnList = useRef<number | undefined>(undefined);
  const scope = network.members;
  const agent = selected ? network.byAgent.get(selected) : undefined;
  const review = useContext(ReviewContext);
  const changed = agent
    ? review.runs.get(agent.run.id)?.filter((f) => !f.undone && !f.image)
    : undefined;
  const events = useMemo(
    () =>
      agent
        ? flow.signals.filter(
            (e) => network.forRun(e.sourceRun) === agent || network.forRun(e.targetRun) === agent,
          )
        : flow.signals,
    [flow.signals, network, agent],
  );
  const current = replay?.events[replay.index];
  const replayLabel = replay
    ? `${replay.playing ? tr("回放中") : replay.ended ? tr("回放结束") : tr("已暂停")} ${replay.index + 1}/${replay.events.length}`
    : "";
  const latest = current ?? events.at(-1);
  const batch = useMemo(() => {
    if (replay)
      return replay.start === undefined
        ? recentBatch(replay.events, replay.index)
        : replay.events.slice(replay.start, replay.index + 1);
    const live = agent
      ? flow.pulses.filter(
          (e) => network.forRun(e.sourceRun) === agent || network.forRun(e.targetRun) === agent,
        )
      : flow.pulses;
    return live.length ? live : recentBatch(events);
  }, [replay, flow.pulses, events, agent, network]);
  const lastInBatch = batch.at(-1);
  const moving = !!replay || (!!lastInBatch && flow.pulses.includes(lastInBatch));
  const totals = network.counts;
  const filtered = scope.filter(
    (a) =>
      (!filter || a.phase === filter) &&
      [a.name, a.identity, a.duty, a.tool, a.run.peer?.request].some((text) =>
        text?.toLowerCase().includes(query.trim().toLowerCase()),
      ),
  );
  const waitingFor = (a: Agent) =>
    a.waitingFor.length
      ? tr(
          "等待 {0}",
          a.waitingFor.map((id) => network.byAgent.get(id)?.name ?? tr("结果")).join(tr("、")),
        )
      : tr("等待队友消息");
  const active = scope.some((a) => busy(a.run));

  useEffect(() => {
    if (!pendingReplay || !events.length || flow.loading) return;
    if (flow.more && !flow.error) {
      void flow.older(true);
      return;
    }
    requestReplay(false);
    play({ events, start: 0, index: panorama ? batchEnd(events, 0) : 0, playing: true });
  }, [events, pendingReplay, panorama, flow]);
  useEffect(() => {
    if (!current || wide) return;
    const item = rail.current?.querySelector<HTMLElement>('[data-current="true"]');
    item?.scrollIntoView({ block: "nearest" });
  }, [current, wide]);

  useEffect(() => {
    if (!replay?.playing) return;
    const timer = window.setTimeout(
      () => {
        play(
          replay.index + 1 < replay.events.length
            ? {
                ...replay,
                start: replay.index + 1,
                index: panorama ? batchEnd(replay.events, replay.index + 1) : replay.index + 1,
              }
            : { ...replay, playing: false, ended: true },
        );
      },
      panorama ? 1800 : 2100,
    );
    return () => window.clearTimeout(timer);
  }, [replay, panorama]);

  function pick(a: Agent) {
    if (!panorama || list) expand(false);
    if (list) returnList.current = rail.current?.scrollTop ?? 0;
    requestReplay(false);
    play(undefined);
    select(a.id);
    showList(false);
    rail.current?.scrollTo({ top: 0 });
  }
  function clear() {
    requestReplay(false);
    returnList.current = undefined;
    play(undefined);
    select(undefined);
    filterBy(undefined);
    search("");
    showList(false);
    showMore(40);
    showMembers(50);
  }
  function unselect() {
    if (returnList.current === undefined) {
      clear();
      return;
    }
    const top = returnList.current;
    returnList.current = undefined;
    play(undefined);
    select(undefined);
    showList(true);
    requestAnimationFrame(() => rail.current?.scrollTo({ top }));
  }
  function back() {
    if (replay) {
      play(undefined);
      return;
    }
    if (agent) {
      unselect();
      return;
    }
    if (list) {
      clear();
      return;
    }
    close();
  }
  function openMembers(phase?: Phase) {
    expand(false);
    clear();
    filterBy(phase);
    showList(true);
    rail.current?.scrollTo({ top: 0 });
  }
  function replayEvent(event: AgentSignal) {
    const index = events.findIndex((e) => e.sequence === event.sequence);
    if (index >= 0) play({ events, index, playing: false });
  }
  const activity =
    agent?.phase === "waiting" ? waitingFor(agent) : agent && nativeText(agent.run.message);
  const grouped = useMemo(() => signalGroups(events), [events]);
  const position = current ? grouped.findIndex((g) => g.event.sequence >= current.sequence) : -1;
  const end =
    position < 0 ? grouped.length : Math.min(grouped.length, Math.max(eventLimit, position + 5));
  const history = grouped.slice(Math.max(0, end - eventLimit), end).reverse();
  return (
    <Modal
      title={peers.length ? tr("团队协作") : tr("运行")}
      status={tr(
        "{0} 个 Agent · {1}{2} 次交互{3}",
        network.members.length,
        events.length,
        flow.more ? "+" : "",
        current ? tr(" · 历史回放，成员显示当前状态") : "",
      )}
      onClose={close}
      className={`flow-modal${wide ? " flow-wide" : panorama ? " flow-ensemble" : ""}`}
    >
      {peers.length === 0 && (
        <MemberDetails
          timeline
          sessionId={root.sessionId}
          member={root.member}
          initialRun={root.id}
          close={close}
        />
      )}
      {peers.length > 0 && (
        <div className="flow-shell">
          <div className="flow-main">
            <div className="flow-summary">
              {(agent || list || replay) && (
                <button
                  type="button"
                  className="icon-button"
                  aria-label={tr("返回上一级")}
                  onClick={back}
                >
                  <ArrowLeft size={16} />
                </button>
              )}
              {scope.length > 2 ? (
                <div className="flow-view-switch" role="toolbar" aria-label={tr("协作视图")}>
                  <button type="button" aria-pressed={panorama} onClick={() => setOverview(true)}>
                    {tr("全景")}
                  </button>
                  <button type="button" aria-pressed={!panorama} onClick={() => setOverview(false)}>
                    {tr("双人")}
                  </button>
                </div>
              ) : (
                <strong>{tr("全部成员")}</strong>
              )}
              {phaseOrder
                .filter((p) => totals[p] > 0)
                .map((p) => (
                  <button
                    key={p}
                    type="button"
                    data-phase={p}
                    aria-pressed={list && filter === p}
                    onClick={() => openMembers(p)}
                  >
                    <i />
                    {phaseText[p]} <b>{totals[p]}</b>
                  </button>
                ))}
              {network.members.some((item) => item.run.status === "running") && (
                <button
                  type="button"
                  className="flow-stop-all"
                  title={tr("停止全部协作成员及仍在运行的发起请求")}
                  onClick={() => {
                    setStopError("");
                    void invoke("chat_cancel", { runId: root.id, group: true }).catch((e) =>
                      setStopError(errorMessage(e)),
                    );
                  }}
                >
                  <Square size={10} fill="currentColor" />
                  {tr("全部停止")}
                </button>
              )}
            </div>
            <div className="flow-stage">
              <button
                type="button"
                className="icon-button flow-zoom"
                aria-label={wide ? tr("显示交互记录") : tr("放大协作画面")}
                title={wide ? tr("显示交互记录") : tr("放大协作画面")}
                onClick={() => expand(!wide)}
              >
                {wide ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
              </button>
              {panorama ? (
                <FlowPanorama
                  network={network}
                  selected={agent?.id}
                  batch={batch}
                  moving={moving}
                  replay={!!replay}
                  paused={replay ? !replay.playing : !moving}
                  onChoose={pick}
                />
              ) : (
                <FlowCanvas
                  network={network}
                  selected={agent?.id}
                  pulses={current ? [current] : flow.pulses}
                  event={latest}
                  paused={replay ? !replay.playing : !active && !flow.pulses.length}
                  onChoose={pick}
                />
              )}
              <div className="flow-transport" data-kind={latest?.kind}>
                {events.length > 0 && (
                  <button
                    type="button"
                    className="icon-button"
                    aria-label={replay?.playing ? tr("暂停回放") : tr("回放交互")}
                    title={
                      replay?.playing
                        ? tr("暂停回放")
                        : replay && replay.index < replay.events.length - 1
                          ? tr("继续回放")
                          : tr("回放历史交互，不会重新运行任务")
                    }
                    onClick={() => {
                      if (replay?.playing) play({ ...replay, playing: false });
                      else if (replay && replay.index < replay.events.length - 1)
                        play({ ...replay, playing: true });
                      else requestReplay(true);
                    }}
                  >
                    {replay?.playing ? (
                      <Pause size={15} />
                    ) : replay && replay.index < replay.events.length - 1 ? (
                      <Play size={15} />
                    ) : (
                      <RotateCcw size={15} />
                    )}
                  </button>
                )}
                {latest ? (
                  <div className="flow-now">
                    {panorama && (
                      <span className="panorama-message" title={latest.preview ?? undefined}>
                        {network.forRun(latest.sourceRun)?.name} →{" "}
                        {network.forRun(latest.targetRun)?.name}
                        {latest.preview ? ` · ${latest.preview}` : ""}
                      </span>
                    )}
                    <small>
                      {pendingReplay && flow.loading
                        ? tr("读取历史…")
                        : current
                          ? replayLabel
                          : active
                            ? tr("最近")
                            : tr("最后一次")}{" "}
                      · {actionText(latest)} · {time.format(new Date(latest.at))}
                    </small>
                  </div>
                ) : (
                  <span className="flow-empty">
                    {active ? tr("新消息将在这里显示") : tr("暂无可回放的记录")}
                  </span>
                )}
                {replay && (
                  <>
                    <input
                      aria-label={tr("回放位置")}
                      type="range"
                      aria-valuetext={replayLabel}
                      min={0}
                      max={replay.events.length - 1}
                      value={replay.index}
                      onChange={(e) =>
                        play({
                          events: replay.events,
                          index: Number(e.target.value),
                          playing: false,
                        })
                      }
                    />
                    <button
                      type="button"
                      aria-label={tr("退出回放")}
                      className="icon-button"
                      onClick={() => play(undefined)}
                    >
                      <X size={15} />
                    </button>
                  </>
                )}
              </div>
            </div>
          </div>
          <aside className="flow-rail" aria-label={tr("协作记录")}>
            <div className="flow-tabs">
              <button type="button" aria-pressed={!list} onClick={clear}>
                {tr("交互记录")}
              </button>
              <button type="button" aria-pressed={list} onClick={() => openMembers()}>
                {tr("成员 ·")} {scope.length}
              </button>
            </div>
            <div ref={rail} className="flow-feed">
              {flow.error && <p role="alert">{flow.error}</p>}
              {stopError && <p role="alert">{stopError}</p>}
              {list ? (
                <div className="flow-roster">
                  <label className="flow-search">
                    <Search size={14} />
                    <input
                      type="search"
                      aria-label={tr("搜索成员")}
                      placeholder={tr("搜索成员、职责或文件")}
                      value={query}
                      onChange={(e) => {
                        search(e.target.value);
                        showMembers(50);
                      }}
                    />
                  </label>
                  {filter && (
                    <button
                      className="flow-filter"
                      type="button"
                      onClick={() => filterBy(undefined)}
                    >
                      {phaseText[filter]} · {totals[filter]} <X size={12} />
                    </button>
                  )}
                  {filtered.slice(0, memberLimit).map((a) => (
                    <button
                      key={a.id}
                      type="button"
                      className="flow-person"
                      data-phase={a.phase}
                      title={agentLabel(a)}
                      onClick={() => pick(a)}
                    >
                      <AgentIcon runtime={a.run.member.runtime} size={19} />
                      <span>
                        <strong>
                          {a.name}
                          {a.identity !== a.name ? ` · ${a.identity}` : ""}
                        </strong>
                        <small>
                          {a.duty ||
                            (!flow.roles[a.run.id] && !a.run.peer?.parentRun
                              ? busy(a.run)
                                ? tr("待公布分工")
                                : tr("未公布分工")
                              : a.phase === "waiting"
                                ? waitingFor(a)
                                : (a.run.peer?.request ?? nativeText(a.run.message)))}
                        </small>
                      </span>
                      <em>{phaseText[a.phase]}</em>
                    </button>
                  ))}
                  {!filtered.length && <p className="flow-empty">{tr("没有匹配的成员")}</p>}
                  {filtered.length > memberLimit && (
                    <button
                      className="text-button"
                      type="button"
                      onClick={() => showMembers((n) => n + 50)}
                    >
                      {tr("查看更多成员")}
                    </button>
                  )}
                </div>
              ) : (
                <>
                  {agent && (
                    <div className="flow-selected" data-phase={agent.phase} key={agent.id}>
                      <div>
                        <AgentIcon runtime={agent.run.member.runtime} size={20} />
                        <strong>{agent.name}</strong>
                        <button
                          type="button"
                          className="icon-button"
                          aria-label={tr("清除选择")}
                          onClick={unselect}
                        >
                          <X size={15} />
                        </button>
                      </div>
                      <small>
                        {[...new Set([agent.identity, agent.tool])].join(" · ")}
                        {agent.run.wakeCount ? tr(" · 已唤醒 {0}/5 次", agent.run.wakeCount) : ""}
                      </small>
                      {panorama && <p className="flow-local">{tr("已聚焦该成员的收发记录")}</p>}
                      {agent.duty ? (
                        <p>{agent.duty}</p>
                      ) : agent.run.peer?.parentRun ? (
                        <p>{agent.run.peer.request}</p>
                      ) : (
                        !flow.roles[agent.run.id] && (
                          <p>{busy(agent.run) ? tr("待公布分工") : tr("未公布分工")}</p>
                        )
                      )}
                      <p className="flow-state">{activity}</p>
                      {!!changed?.length && (
                        <button
                          type="button"
                          className="text-button"
                          title={changed.map((file) => file.path).join("\n")}
                          onClick={() => {
                            close();
                            review.show(
                              changed.length === 1 ? changed[0] : undefined,
                              agent.run.id,
                            );
                          }}
                        >
                          {tr("查看")} {changed.length} {tr("个文件变更")}{" "}
                          <ChevronRight size={13} />
                        </button>
                      )}
                      <div>
                        <button
                          className="text-button"
                          type="button"
                          onClick={() => showDetails(agent.run)}
                        >
                          {tr("运行详情")} <ChevronRight size={13} />
                        </button>
                        {agent.run.status === "running" && (
                          <button
                            type="button"
                            className="flow-stop"
                            title={tr("只停止这位成员")}
                            onClick={() => {
                              setStopError("");
                              void invoke("chat_cancel", { runId: agent.run.id }).catch((e) =>
                                setStopError(errorMessage(e)),
                              );
                            }}
                          >
                            <Square fill="currentColor" size={10} />
                            {tr("单独停止")}
                          </button>
                        )}
                      </div>
                    </div>
                  )}
                  {history.map(({ event, count, first }) => (
                    <button
                      key={first}
                      className="flow-event"
                      data-kind={event.kind}
                      data-current={
                        !!current && current.sequence >= first && current.sequence <= event.sequence
                      }
                      type="button"
                      onClick={() => replayEvent(event)}
                    >
                      <span>
                        <b>{actionText(event)}</b>
                        {count > 1 && (
                          <em>
                            {tr("连续")} {count} {tr("次")}
                          </em>
                        )}
                        <time dateTime={event.at}>{time.format(new Date(event.at))}</time>
                      </span>
                      <SignalRow event={event} network={network} />
                      {event.preview && (
                        <span className="flow-excerpt" title={event.preview}>
                          {event.preview}
                        </span>
                      )}
                    </button>
                  ))}
                  {!history.length && !flow.error && (
                    <p className="flow-empty">{tr("暂无交互记录")}</p>
                  )}
                  {(grouped.length > eventLimit || flow.more) && (
                    <button
                      type="button"
                      className="text-button"
                      disabled={flow.loading}
                      onClick={() => {
                        if (grouped.length <= eventLimit) void flow.older();
                        showMore((n) => n + 40);
                      }}
                    >
                      {flow.loading ? tr("正在读取…") : tr("更早的交互")}
                    </button>
                  )}
                </>
              )}
            </div>
          </aside>
        </div>
      )}
      {inspect && (
        <MemberDetails
          key={inspect.id}
          sessionId={root.sessionId}
          member={inspect.member}
          initialRun={inspect.id}
          close={() => showDetails(undefined)}
        />
      )}
    </Modal>
  );
}
