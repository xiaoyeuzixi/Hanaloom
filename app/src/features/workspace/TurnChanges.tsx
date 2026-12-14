import { invoke } from "@tauri-apps/api/core";
import { ChevronDown, ChevronUp, FileDiff, GitBranch, Plus } from "lucide-react";
import { createContext, useContext, useMemo, useState } from "react";
import type { TurnFile, WorkspaceAction } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { ChangeTree } from "./ChangeTree";
import { fileMenuEvents, WorkspaceLinks } from "./fileMenu";

export const ReviewContext = createContext<{
  session: string;
  project: string;
  runs: ReadonlyMap<string, TurnFile[]>;
  delegated: ReadonlyMap<string, TurnFile[]>;
  show: (file?: TurnFile, run?: string) => void;
  openFile: (root: string, path: string) => void;
}>({
  session: "",
  project: "",
  runs: new Map(),
  delegated: new Map(),
  show: () => {},
  openFile: () => {},
});

function Totals({ files }: { files: TurnFile[] }) {
  const live = files.filter((f) => !f.undone && !f.image);
  if (!live.length) return null;
  return (
    <span className="review-totals" title={tr("增加和删除的行数")}>
      <b>+{live.reduce((n, f) => n + f.added, 0)}</b>{" "}
      <span>−{live.reduce((n, f) => n + f.removed, 0)}</span>
    </span>
  );
}
export function ChangeBadge() {
  const { runs, show } = useContext(ReviewContext);
  const { live, count } = useMemo(() => {
    const live = Array.from(runs.values())
      .flat()
      .filter((file) => !file.undone);
    return { live, count: new Set(live.map((file) => file.path)).size };
  }, [runs]);
  if (!count) return null;
  return (
    <button
      className="review-badge"
      type="button"
      onClick={() => show()}
      title={tr("查看本次会话的文件和各轮差异")}
    >
      <span>
        {count} {tr("个文件已更改")}
      </span>
      {live.length === count && <Totals files={live} />}
    </button>
  );
}
export function TurnCard({ run }: { run: string }) {
  const { runs, delegated, show, openFile, session, project } = useContext(ReviewContext);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [expanded, setExpanded] = useState(false);
  const links = useContext(WorkspaceLinks);
  const child = delegated.get(run);
  const rows = child ? [...(runs.get(run) ?? []), ...child] : runs.get(run);
  if (!rows?.length) return null;
  const created = rows.filter((file) => file.created && !file.undone).length;
  const paths = new Set(rows.map((file) => file.path));
  return (
    <section className="turn-edits" aria-label={tr("本轮文件变更")}>
      <div className="turn-edits-head">
        <FileDiff size={17} />
        <div>
          <strong>
            {child
              ? tr("协作修改了 {0} 个文件", paths.size)
              : created === rows.length
                ? tr("创建了 {0} 个文件", created)
                : tr("编辑了 {0} 个文件", rows.length)}
          </strong>
          {paths.size === rows.length && <Totals files={rows} />}
        </div>
        {!child && rows.some((f) => !f.undone && !f.image) && (
          <button
            type="button"
            disabled={busy}
            className="turn-undo text-button"
            onClick={async () => {
              setBusy(true);
              setError("");
              try {
                await invoke("workspace_action", {
                  sessionId: session,
                  projectId: project,
                  action: { kind: "undoTurn", runId: run },
                });
              } catch (e) {
                setError(errorMessage(e));
              } finally {
                setBusy(false);
              }
            }}
          >
            {tr("撤销")}
          </button>
        )}
        <button
          type="button"
          className="turn-review"
          onClick={() => show(undefined, child ? undefined : run)}
        >
          {tr("查看变更")}
        </button>
      </div>
      {error && (
        <p className="workspace-note" role="alert">
          {error}
        </p>
      )}
      {(expanded ? rows : rows.slice(0, 3)).map((f) => (
        <button
          className="edit-file-row"
          key={`${f.runId}/${f.path}`}
          type="button"
          data-created={f.created && !f.undone}
          aria-haspopup={!f.undone ? "menu" : undefined}
          onClick={() => (f.created && !f.undone ? openFile("project", f.path) : show(f))}
          {...(links && !f.undone ? fileMenuEvents(f.path, links.menu, "project") : {})}
        >
          <span title={f.path}>{f.path}</span>
          {child && <small>{f.member}</small>}
          {f.undone ? (
            <small>{tr("已撤销")}</small>
          ) : f.image ? (
            <FileStatus file={f} />
          ) : f.created ? (
            <small>{tr("新建")}</small>
          ) : (
            <Totals files={[f]} />
          )}
        </button>
      ))}
      {rows.length > 3 && (
        <button
          className="edit-expand"
          type="button"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? tr("收起文件") : tr("再显示 {0} 个文件", rows.length - 3)}
          {expanded ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
        </button>
      )}
    </section>
  );
}
export function ConversationEdits({
  run,
  onFile,
  clear,
  asTree = false,
  filter = "",
}: {
  run?: string;
  onFile: (f: TurnFile) => void;
  clear: () => void;
  asTree?: boolean;
  filter?: string;
}) {
  const { runs } = useContext(ReviewContext);
  const links = useContext(WorkspaceLinks);
  const query = filter.toLowerCase();
  const groups = Array.from(run ? [[run, runs.get(run) ?? []] as const] : runs).flatMap(
    ([id, files]) => {
      const items = query ? files.filter((f) => f.path.toLowerCase().includes(query)) : files;
      return items.length ? [{ id, items }] : [];
    },
  );
  return (
    <div className="conversation-edits">
      {run && (
        <button type="button" className="text-button" onClick={clear}>
          {tr("查看整个会话")}
        </button>
      )}
      {!groups.length && (
        <p className="workspace-note">
          {filter ? tr("没有匹配的文件") : tr("此会话暂无已记录的文件修改")}
        </p>
      )}
      {groups.map(({ id, items }) => (
        <section className="workspace-changes" key={id}>
          <h3>
            {items[0]?.member}{" "}
            <small>
              · {items.length} {tr("个文件")}
            </small>
          </h3>
          {asTree ? (
            <ChangeTree
              rows={items.map((f) => ({
                path: f.path,
                root: "project",
                source: f.path,
                suffix: <FileStatus file={f} />,
                open: () => onFile(f),
              }))}
            />
          ) : (
            items.map((f) => (
              <button
                key={f.path}
                className="edit-file-row"
                data-created={f.created && !f.undone}
                type="button"
                onClick={() => onFile(f)}
                {...(links && !f.undone ? fileMenuEvents(f.path, links.menu, "project") : {})}
              >
                <span title={f.path}>{f.path}</span>
                <FileStatus file={f} />
              </button>
            ))
          )}
        </section>
      ))}
    </div>
  );
}
function FileStatus({ file }: { file: TurnFile }) {
  if (file.undone) return <small>{tr("已撤销")}</small>;
  if (file.image) return <small>{tr("图片")}</small>;
  return <Totals files={[file]} />;
}
export function BranchBar({
  session,
  project,
  git,
  branch,
  editable,
}: {
  session: string;
  project: string;
  git: boolean;
  branch: string | null;
  editable: boolean;
}) {
  const [form, setForm] = useState(false);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <div className="workspace-branch">
      <div>
        <GitBranch size={14} />
        <span>{git ? (branch ?? tr("分离的 HEAD")) : tr("尚未使用 Git")}</span>
        {editable && (
          <button
            type="button"
            className="text-button"
            aria-expanded={form}
            onClick={() => {
              setForm(!form);
              setError("");
              setName(git ? "" : "main");
            }}
          >
            {git ? (
              <>
                <Plus size={13} />
                {tr("新建分支")}
              </>
            ) : (
              tr("初始化 Git")
            )}
          </button>
        )}
      </div>
      {form && (
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (busy || !name.trim()) return;
            setBusy(true);
            setError("");
            const action: WorkspaceAction = {
              kind: git ? "createBranch" : "initialize",
              branch: name.trim(),
            };
            try {
              await invoke("workspace_action", { sessionId: session, projectId: project, action });
              setForm(false);
            } catch (e) {
              setError(errorMessage(e));
            } finally {
              setBusy(false);
            }
          }}
        >
          <label>
            {tr("分支名称")}
            <input
              autoComplete="off"
              value={name}
              placeholder="feature/sidebar"
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <div>
            <button type="button" className="text-button" onClick={() => setForm(false)}>
              {tr("取消")}
            </button>
            <button type="submit" className="turn-review" disabled={busy || !name.trim()}>
              {git ? tr("创建并切换") : tr("初始化")}
            </button>
          </div>
        </form>
      )}
      {error && (
        <p className="workspace-note" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
