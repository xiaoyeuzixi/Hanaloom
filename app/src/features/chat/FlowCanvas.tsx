import { ArrowLeft, ArrowRight } from "lucide-react";
import { AgentIcon } from "../../components/AgentIcon";
import type { AgentSignal } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import {
  type Agent,
  type AgentNetwork,
  activeMembers,
  agentLabel,
  exchange,
  phaseText,
} from "./agentMap";
import { SignalRibbon } from "./SignalRibbon";

export const signalName = {
  get start() {
    return tr("发起委托");
  },
  get wake() {
    return tr("唤醒队友");
  },
  get message() {
    return tr("发送消息");
  },
  get result() {
    return tr("读取结果");
  },
};
const verbs = {
  start: ["发起委托", "受邀"],
  wake: ["唤醒", "继续工作"],
  message: ["发送", "收到"],
  result: ["提供结果", "读取结果"],
} as const;

export function FlowCanvas({
  network,
  pulses,
  event,
  paused,
  selected,
  onChoose,
}: {
  network: AgentNetwork;
  pulses: AgentSignal[];
  event?: AgentSignal;
  paused: boolean;
  selected?: string;
  onChoose: (member: Agent) => void;
}) {
  const pair = exchange(network, event);
  const activity = activeMembers(network, pulses);
  const moving = !!event && pulses.some((p) => p.sequence === event.sequence);
  const { members, counts } = network;
  const active = counts.working + counts.waiting + counts.stopping > 0;
  const endpoint = (agent: Agent, sends: boolean) => {
    if (!event) return null;
    const action = event.post
      ? sends
        ? tr("发言")
        : tr("已读")
      : tr(verbs[event.kind][sends ? 0 : 1]);
    return (
      <button
        key={agent.id}
        type="button"
        className="flow-speaker"
        data-sends={sends}
        data-agent={agent.id}
        title={`${agentLabel(agent)} · ${action}`}
        onClick={() => onChoose(agent)}
      >
        <AgentIcon runtime={agent.run.member.runtime} size={46} />
        <strong>{agent.name}</strong>
        <small>{action}</small>
      </button>
    );
  };

  return (
    <div className="flow-canvas" data-paused={paused} data-count={members.length}>
      {pair && event ? (
        <div className="flow-scene" data-sequence={event.sequence} data-reverse={pair.reverse}>
          <div className="flow-quote" key={event.sequence}>
            <span className="flow-direction">
              <b>{pair.left.name}</b>
              {pair.reverse ? (
                <ArrowLeft size={18} aria-label={tr("向左")} />
              ) : (
                <ArrowRight size={18} aria-label={tr("向右")} />
              )}
              <b>{pair.right.name}</b>
            </span>
            <p title={event.preview ?? undefined}>
              {event.preview || (event.post ? tr("群聊消息已读") : signalName[event.kind])}
            </p>
          </div>
          <div className="flow-exchange">
            {endpoint(pair.left, !pair.reverse)}
            <SignalRibbon
              sequence={event.sequence}
              reverse={pair.reverse}
              moving={moving}
              paused={paused}
              kind={event.kind}
            />
            {endpoint(pair.right, pair.reverse)}
          </div>
        </div>
      ) : (
        <div className="flow-standby">
          <div aria-hidden="true">
            {members.slice(0, 5).map((a) => {
              return a && <AgentIcon key={a.id} runtime={a.run.member.runtime} size={36} />;
            })}
          </div>
          <strong>{active ? tr("等待首次交互") : tr("暂无成员交互")}</strong>
        </div>
      )}
      {members.length <= 9 && (
        <section className="flow-seats" aria-label={tr("成员与当前状态")}>
          {members.map((member) => {
            const { id, name, phase, run } = member;
            const label = `${agentLabel(member)} · ${phaseText[phase]} · ${nativeText(run.message)}`;
            return (
              <button
                key={id}
                type="button"
                className="flow-seat"
                data-phase={phase}
                data-active={activity.has(id)}
                aria-pressed={id === selected}
                aria-label={label}
                title={label}
                onClick={() => onChoose(member)}
              >
                <AgentIcon runtime={run.member.runtime} size={21} />
                <span>
                  <strong>{name}</strong>
                  <small>
                    <i />
                    {phaseText[phase]}
                  </small>
                </span>
              </button>
            );
          })}
        </section>
      )}
    </div>
  );
}
