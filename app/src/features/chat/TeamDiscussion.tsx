import { invoke } from "@tauri-apps/api/core";
import { MessagesSquare, Reply } from "lucide-react";
import { memo, useEffect, useMemo, useState } from "react";
import { useLocale } from "../../appearance";
import { MarkdownBody } from "../../components/MarkdownBody";
import type { TeamPost } from "../../generated/contracts";
import { dateFormat, tr } from "../../i18n.ts";
import { chatChanges, watchChanges } from "../../state/coalesceReads";
import { errorMessage } from "../../state/useApplication";
import "./team-discussion.css";

const clock = dateFormat({
  hour12: false,
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});

const historyPage = 20;

const Post = memo(function Post({ post, parent }: { post: TeamPost; parent?: TeamPost }) {
  useLocale();
  const [full, setFull] = useState(false);
  const long = post.text.length > 300;
  return (
    <li data-post={post.sequence} data-plan={post.plan}>
      <header>
        <strong>{post.plan === "feedback" ? tr("你") : post.name}</strong>
        {post.plan && (
          <span>
            {post.plan === "propose"
              ? tr("提交方案 #{0}", post.sequence)
              : post.plan === "agree"
                ? tr("认可方案 #{0}", post.replyTo)
                : post.plan === "object"
                  ? tr("对 #{0} 提出异议", post.replyTo)
                  : tr("补充意见")}
          </span>
        )}
        {post.to && (
          <span>
            {tr("发给")} {post.to}
          </span>
        )}
        {parent && (
          <span title={parent.text}>
            <Reply size={12} /> {parent.name}
          </span>
        )}
        <time dateTime={post.at}>{clock.format(new Date(post.at))}</time>
      </header>
      {parent && !post.plan && <blockquote>{parent.text}</blockquote>}
      {post.plan !== "agree" && (
        <MarkdownBody text={long && !full ? `${post.text.slice(0, 280)}…` : post.text} />
      )}
      {long && (
        <button type="button" className="text-button" onClick={() => setFull(!full)}>
          {full ? tr("收起") : tr("展开全文")}
        </button>
      )}
    </li>
  );
});

export function TeamDiscussion({
  root,
  session,
  active,
  independent = false,
}: {
  root: string;
  session: string;
  active: boolean;
  independent?: boolean;
}) {
  const [posts, setPosts] = useState<TeamPost[]>();
  const [first, setFirst] = useState<number>();
  const [error, setError] = useState("");
  useEffect(() => {
    let rows: TeamPost[] = [];
    const reads = watchChanges({
      subscribe: chatChanges(session),
      read: async () => {
        let page: TeamPost[];
        do {
          page = await invoke<TeamPost[]>("team_posts", {
            root,
            after: rows.at(-1)?.sequence ?? 0,
          });
          if (page.length) rows = rows.concat(page);
        } while (page.length === 32);
        return rows;
      },
      update: (data) => {
        // 只在首次打开时折叠历史。新发言始终追加，保留上方消息、展开状态和阅读位置。
        setFirst((start) => start ?? Math.max(0, data.length - historyPage));
        setPosts(data);
        setError("");
        return active;
      },
      delay: 120,
      onError: (e) => setError(errorMessage(e)),
    });
    return () => reads.dispose();
  }, [root, session, active]);
  const bySequence = useMemo(() => new Map(posts?.map((post) => [post.sequence, post])), [posts]);
  if (!posts && !error) return null;
  const entries = independent ? (posts?.filter((p) => p.plan === "feedback") ?? []) : (posts ?? []);
  if (independent && !entries.length && !error) return null;
  const title = independent ? tr("你的补充") : tr("团队群聊");
  return (
    <section className="team-discussion" aria-label={title}>
      <header>
        <MessagesSquare size={15} />
        <strong>{title}</strong>
        {entries.length > 0 && (
          <small>
            {entries.length} {tr("条")}
          </small>
        )}
        {!!first && (
          <button
            type="button"
            className="text-button"
            onClick={() => setFirst(Math.max(0, first - historyPage))}
          >
            {tr("查看更早发言")}
          </button>
        )}
      </header>
      {error && <p role="alert">{error}</p>}
      {!entries.length && !error && <p>{active ? tr("等待成员发言…") : tr("暂无群聊发言")}</p>}
      <ol>
        {entries.slice(first).map((post) => (
          <Post key={post.sequence} post={post} parent={bySequence.get(post.replyTo ?? 0)} />
        ))}
      </ol>
    </section>
  );
}
