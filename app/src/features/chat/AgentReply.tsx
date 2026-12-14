import type { ReactNode } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import { MarkdownBody } from "../../components/MarkdownBody";
import type { ChatEntry, ChatRun } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { RunActivity } from "./RunActivity";
import { useChatPreview } from "./useChatPreview";
import { WebSources } from "./WebSources";

export function AgentReply({
  run,
  entries,
  inspect,
  active,
  latest,
  children,
}: {
  run?: ChatRun;
  entries: ChatEntry[];
  inspect: (run: ChatRun) => void;
  active: boolean;
  latest?: boolean;
  children?: ReactNode;
}) {
  const { runtimeName } = useIntegrations();
  const preview = useChatPreview(active ? run?.id : undefined);
  if (!preview && !entries.length && !run?.research && !children) return null;
  const tool = run ? runtimeName(run.member.runtime) : "Agent";
  const name = run?.member.name;
  const body = entries.map((entry) => (
    <div key={entry.sequence} data-history-sequence={entry.sequence}>
      <MarkdownBody
        text={entry.text}
        sources={entry.citations}
        runId={entry.runId}
        paragraphRefs={entry.paragraphRefs}
      />
    </div>
  ));
  return (
    <article className="chat-message assistant agent-reply-card" aria-label={tr("{0}的回复", tool)}>
      <div className="agent-reply-heading">
        <button
          type="button"
          className="chat-message-label member-signature"
          disabled={!run}
          aria-label={tr("查看{0}的运行详情", name && name !== "助手" ? name : tool)}
          onClick={() => run && inspect(run)}
        >
          <span className="agent-glyph" aria-hidden="true">
            <AgentIcon runtime={run?.member.runtime ?? ""} size={16} />
          </span>
          <strong>{tool}</strong>
          {name && name !== "助手" && name !== tool && <span>{name}</span>}
        </button>
        {children}
      </div>
      {run && (
        <RunActivity
          key={run.id}
          id={run.id}
          session={run.sessionId}
          current={run.message}
          active={active}
          eager={latest}
        />
      )}
      {body}
      {preview && <div className="chat-message-text">{preview}</div>}
      {run && <WebSources run={run} entries={entries} />}
    </article>
  );
}
