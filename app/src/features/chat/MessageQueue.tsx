import { Clock3, X } from "lucide-react";
import type { QueuedMessage } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";

export function MessageQueue({
  items,
  activeRoot,
  running,
  disabled,
  archived,
  act,
}: {
  items: QueuedMessage[];
  activeRoot?: string;
  running: boolean;
  disabled: boolean;
  archived: boolean;
  act: (item: QueuedMessage, action: "insert" | "send" | "remove") => void;
}) {
  return (
    <section className="chat-queue" aria-label={tr("待发消息")}>
      <div className="chat-queue-heading" role="status">
        <Clock3 size={13} />
        {activeRoot && items.every((item) => item.root === activeRoot && !item.error)
          ? tr("{0} 条排队中 · 完成后依次发送", items.length)
          : tr("{0} 条待发 · 已保留", items.length)}
      </div>
      <ol>
        {items.map((item, index) => {
          const live = activeRoot === item.root;
          return (
            <li key={item.requestId}>
              <details>
                <summary
                  className="queue-preview"
                  title={tr("查看待发原文")}
                  data-collapse={tr("收起全文")}
                >
                  {item.external && <small>MCP</small>}
                  {item.text}
                </summary>
                <div>{item.text}</div>
              </details>
              <button
                className="queue-action"
                type="button"
                disabled={disabled || archived || (running && !live)}
                onClick={() => act(item, live ? "insert" : "send")}
              >
                {live ? tr("立即插入") : tr("发送")}
              </button>
              <button
                className="queue-action queue-remove"
                type="button"
                disabled={disabled}
                aria-label={tr("移除第 {0} 条待发消息", index + 1)}
                title={tr("移除")}
                onClick={() => act(item, "remove")}
              >
                <X size={14} />
              </button>
              {item.error && (
                <p className="queue-error" role="status">
                  {nativeText(item.error)}
                </p>
              )}
            </li>
          );
        })}
      </ol>
    </section>
  );
}
