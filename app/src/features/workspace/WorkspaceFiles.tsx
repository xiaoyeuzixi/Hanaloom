import { invoke } from "@tauri-apps/api/core";
import {
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  File,
  FileCode2,
  Folder,
  FolderOpen,
  GitBranch,
  Undo2,
  WrapText,
} from "lucide-react";
import { useContext, useEffect, useRef, useState } from "react";
import { MarkdownBody } from "../../components/MarkdownBody";
import type {
  ChangeGroup,
  TurnFile,
  WorkspaceQuery,
  WorkspaceResult,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { coalesceReads } from "../../state/coalesceReads";
import { errorMessage } from "../../state/useApplication";
import { ChangeTree } from "./ChangeTree";
import { FilePatch } from "./FilePatch";
import { type FileMenuRequest, fileMenuEvents, WorkspaceLinks } from "./fileMenu";
import { BranchBar, ConversationEdits } from "./TurnChanges";

export type FileLocation = {
  path: string;
  directory?: boolean;
  group?: ChangeGroup;
  turn?: TurnFile;
};
type Scope = {
  session: string;
  project: string;
  root: string;
  refresh: number;
  enabled: boolean;
  live?: boolean;
};

// 忽略已切走的目录与迟到结果。背景刷新沿用当前画面，前一次读取结束后才重新计时。
export function useWorkspaceRead(scope: Scope, query: WorkspaceQuery | null) {
  const key = query && JSON.stringify(query);
  const identity = JSON.stringify([scope.session, scope.project, scope.root, key]);
  const watchesDisk = query?.kind === "turnChanges" ? !!scope.live : query?.kind !== "turnFile";
  const readCurrent = useRef<(() => void) | null>(null);
  const [reply, setReply] = useState<{
    identity: string;
    data?: WorkspaceResult;
    error?: string;
  }>();
  const { session, root, enabled } = scope;
  useEffect(() => {
    if (!key || !session || !enabled) return;
    let active = true;
    let timer = 0;
    const { refresh, dispose } = coalesceReads(async () => {
      if (document.hidden) return;
      window.clearTimeout(timer);
      try {
        const data = await invoke<WorkspaceResult>("workspace_read", {
          sessionId: session,
          root,
          query: JSON.parse(key),
        });
        if (active) setReply({ identity, data });
        if (data.kind === "image") return;
      } catch (e) {
        if (active) setReply({ identity, error: errorMessage(e) });
      } finally {
        if (active && watchesDisk) timer = window.setTimeout(refresh, 5000);
      }
    });
    const read = () => void refresh();
    readCurrent.current = read;
    window.addEventListener("focus", read);
    document.addEventListener("visibilitychange", read);
    return () => {
      active = false;
      readCurrent.current = null;
      dispose();
      window.clearTimeout(timer);
      window.removeEventListener("focus", read);
      document.removeEventListener("visibilitychange", read);
    };
  }, [session, root, key, identity, enabled, watchesDisk]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: 查询位置和刷新序号变化时使用上方已绑定的读取函数。
  useEffect(() => {
    readCurrent.current?.();
  }, [identity, enabled, scope.refresh, watchesDisk]);
  return reply?.identity === identity ? reply : undefined;
}

function Status({ error }: { error?: string }) {
  return (
    <p className="workspace-note" role={error ? "alert" : "status"}>
      {error ?? tr("正在读取…")}
    </p>
  );
}

export function FileTree({
  scope,
  path = "",
  onFile,
  onMenu,
}: {
  scope: Scope;
  path?: string;
  onFile: (f: FileLocation) => void;
  onMenu: (request: FileMenuRequest) => void;
}) {
  const [expanded, setExpanded] = useState<string[]>([]);
  const [offset, setOffset] = useState(0);
  const result = useWorkspaceRead(scope, { kind: "directory", path, offset });
  if (result?.data?.kind !== "directory") return <Status error={result?.error} />;
  return (
    <div className="workspace-tree">
      {result.data.entries.length === 0 && <p className="workspace-note">{tr("目录为空")}</p>}
      {result.data.entries.map((entry) => {
        const child = path ? `${path}/${entry.name}` : entry.name;
        const open = expanded.includes(child);
        const Icon = entry.directory ? (open ? FolderOpen : Folder) : File;
        return (
          <div key={entry.name}>
            <div className="tree-line">
              {entry.directory ? (
                <button
                  type="button"
                  className="tree-disclosure"
                  aria-expanded={open}
                  aria-label={`${open ? tr("收起") : tr("展开")} ${entry.name}`}
                  disabled={entry.linked}
                  onClick={() =>
                    setExpanded((old) =>
                      open ? old.filter((id) => id !== child) : [...old, child],
                    )
                  }
                >
                  {open ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                </button>
              ) : (
                <span className="tree-disclosure" />
              )}
              <button
                type="button"
                className="workspace-row"
                disabled={entry.linked}
                title={entry.linked ? tr("链接 · {0}", child) : child}
                onClick={() => onFile({ path: child, directory: entry.directory })}
                {...(!entry.linked ? fileMenuEvents(child, onMenu, scope.root) : {})}
              >
                <Icon size={15} />
                <span>{entry.name}</span>
                {entry.linked && <small>{tr("链接")}</small>}
              </button>
            </div>
            {entry.directory && open && (
              <FileTree scope={scope} path={child} onFile={onFile} onMenu={onMenu} />
            )}
          </div>
        );
      })}
      <Pages offset={offset} more={result.data.more} onPage={setOffset} />
    </div>
  );
}

function Pages({
  offset,
  more,
  onPage,
}: {
  offset: number;
  more: boolean;
  onPage: (value: number) => void;
}) {
  return offset || more ? (
    <nav className="workspace-pages" aria-label={tr("列表分页")}>
      <button type="button" disabled={!offset} onClick={() => onPage(Math.max(0, offset - 160))}>
        {tr("上一页")}
      </button>
      <span>{Math.floor(offset / 160) + 1}</span>
      <button type="button" disabled={!more} onClick={() => onPage(offset + 160)}>
        {tr("下一页")}
      </button>
    </nav>
  ) : null;
}

const groupNames: Record<ChangeGroup, string> = {
  get conflict() {
    return tr("冲突");
  },
  get staged() {
    return tr("已暂存");
  },
  get unstaged() {
    return tr("未暂存");
  },
  get untracked() {
    return tr("未跟踪");
  },
};
const statusNames: Record<string, string> = {
  get "?"() {
    return tr("新增");
  },
  get A() {
    return tr("新增");
  },
  get M() {
    return tr("修改");
  },
  get R() {
    return tr("重命名");
  },
  get C() {
    return tr("复制");
  },
  get D() {
    return tr("删除");
  },
  get T() {
    return tr("类型变更");
  },
};

export function Changes({
  scope,
  onFile,
  onTurnFile,
  mode,
  onMode,
  run,
  clear,
  asTree = false,
}: {
  scope: Scope;
  onFile: (f: FileLocation) => void;
  onTurnFile: (f: TurnFile) => void;
  mode: "session" | "project";
  onMode: (v: "session" | "project") => void;
  run?: string;
  clear: () => void;
  asTree?: boolean;
}) {
  const [filter, setFilter] = useState("");
  const links = useContext(WorkspaceLinks);
  const [offset, setOffset] = useState(0);
  const result = useWorkspaceRead(scope, { kind: "changes", offset });
  if (result?.data?.kind !== "changes") return <Status error={result?.error} />;
  const { git, changes, more, branch } = result.data;
  return (
    <>
      <BranchBar
        session={scope.session}
        project={scope.project}
        git={git}
        branch={branch}
        editable={scope.root === "project"}
      />
      <fieldset className="review-modes" aria-label={tr("变更范围")}>
        <button type="button" aria-pressed={mode === "session"} onClick={() => onMode("session")}>
          {tr("本次会话")}
        </button>
        <button type="button" aria-pressed={mode === "project"} onClick={() => onMode("project")}>
          {tr("工作区")}
        </button>
      </fieldset>
      {asTree && (
        <input
          type="search"
          className="tree-filter"
          aria-label={tr("筛选变更文件")}
          placeholder={tr("筛选文件…")}
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
      )}
      {mode === "session" ? (
        <ConversationEdits
          run={run}
          onFile={onTurnFile}
          clear={clear}
          asTree={asTree}
          filter={asTree ? filter : ""}
        />
      ) : (
        <>
          {!changes.length && (
            <div className="workspace-empty">
              <GitBranch size={23} />
              <p>{git ? tr("没有变更") : tr("当前目录未使用 Git")}</p>
            </div>
          )}
          {(Object.keys(groupNames) as ChangeGroup[]).map((group) => {
            const rows = changes.filter(
              (c) =>
                c.group === group &&
                (!asTree || c.path.toLowerCase().includes(filter.toLowerCase())),
            );
            return (
              rows.length > 0 && (
                <section
                  className="workspace-changes"
                  key={group}
                  data-group={group}
                  aria-label={groupNames[group]}
                >
                  <h3>
                    {groupNames[group]} <small>{rows.length}</small>
                  </h3>
                  {asTree ? (
                    <ChangeTree
                      rows={rows.map((c) => ({
                        path: c.path,
                        root: scope.root,
                        suffix: (
                          <small data-git-status={c.status}>
                            {statusNames[c.status] ?? tr("冲突")}
                          </small>
                        ),
                        open: () => onFile({ path: c.path, group }),
                      }))}
                    />
                  ) : (
                    rows.map((c) => (
                      <button
                        className="workspace-row"
                        key={c.path}
                        type="button"
                        title={c.path}
                        {...(links ? fileMenuEvents(c.path, links.menu, scope.root) : {})}
                        onClick={() => onFile({ path: c.path, group })}
                      >
                        <File size={14} />
                        <span>
                          {c.previousPath ? `${c.previousPath} → ` : ""}
                          {c.path}
                        </span>
                        <small data-git-status={c.status}>
                          {statusNames[c.status] ?? tr("冲突")}
                        </small>
                      </button>
                    ))
                  )}
                </section>
              )
            );
          })}
          <Pages offset={offset} more={more} onPage={setOffset} />
        </>
      )}
    </>
  );
}

export function FilePreview({
  scope,
  file,
  back,
}: {
  scope: Scope;
  file: FileLocation;
  back: () => void;
}) {
  const [source, setSource] = useState(false);
  const links = useContext(WorkspaceLinks);
  const [undoError, setUndoError] = useState("");
  const [undoing, setUndoing] = useState(false);
  const [undone, setUndone] = useState(false);
  const markdown = /\.(md|markdown)$/i.test(file.path);
  const hasDiff = !!file.turn || (!!file.group && file.group !== "untracked");
  const patch = hasDiff && !source;
  const [wrap, setWrap] = useState(/\.(md|markdown|txt)$/i.test(file.path));
  const lastSlash = file.path.lastIndexOf("/");
  const folder = file.path.slice(0, Math.max(0, lastSlash));
  const result = useWorkspaceRead(
    scope,
    file.turn
      ? { kind: "turnFile", runId: file.turn.runId, path: file.path, source }
      : file.group && (!source || file.group === "untracked")
        ? { kind: "diff", path: file.path, group: file.group }
        : { kind: "file", path: file.path },
  );
  const data = result?.data?.kind === "preview" ? result.data : undefined;
  return (
    <div className="workspace-preview" data-wrap={wrap}>
      <div className="file-preview-head">
        <div className="workspace-path">
          <button className="icon-button" type="button" onClick={back} aria-label={tr("返回列表")}>
            <ChevronLeft size={16} />
          </button>
          <FileCode2 size={19} aria-hidden="true" />
          <div
            className="file-heading"
            title={file.path}
            {...(links ? fileMenuEvents(file.path, links.menu, scope.root) : {})}
          >
            <strong>{file.path.slice(lastSlash + 1)}</strong>
            {folder && <small>{folder}</small>}
          </div>
          {file.group && <small>{groupNames[file.group]}</small>}
          {file.turn && (
            <span className="file-totals">
              <b>+{file.turn.added}</b> −{file.turn.removed}
            </span>
          )}
        </div>
        {(hasDiff || markdown) && (
          <fieldset className="review-modes" aria-label={tr("文件显示方式")}>
            <button type="button" aria-pressed={!source} onClick={() => setSource(false)}>
              {hasDiff ? tr("差异") : tr("预览")}
            </button>
            <button type="button" aria-pressed={source} onClick={() => setSource(true)}>
              {tr("源码")}
            </button>
          </fieldset>
        )}
        <div className="file-preview-actions">
          {data?.text && (patch || source || !markdown) && (
            <button
              type="button"
              className="icon-button"
              title={tr("自动换行")}
              aria-label={tr("自动换行")}
              aria-pressed={wrap}
              onClick={() => setWrap(!wrap)}
            >
              <WrapText size={16} />
            </button>
          )}
          {file.turn && !file.turn.image && (
            <button
              className="icon-button undo-file"
              title={undone || file.turn.undone ? tr("已撤销") : tr("撤销此文件")}
              aria-label={undone || file.turn.undone ? tr("已撤销") : tr("撤销此文件")}
              type="button"
              disabled={undoing || undone || file.turn.undone}
              onClick={async () => {
                if (!file.turn) return;
                setUndoing(true);
                setUndoError("");
                try {
                  await invoke("workspace_action", {
                    sessionId: scope.session,
                    projectId: scope.project,
                    action: { kind: "undoFile", runId: file.turn.runId, path: file.path },
                  });
                  setUndone(true);
                } catch (e) {
                  setUndoError(errorMessage(e));
                } finally {
                  setUndoing(false);
                }
              }}
            >
              <Undo2 size={15} />
            </button>
          )}
        </div>
      </div>
      {undoError && (
        <p className="workspace-note" role="alert">
          {undoError}
        </p>
      )}
      {result?.data?.kind === "image" ? (
        <img className="workspace-image" alt={file.path} src={result.data.url} />
      ) : !data ? (
        <Status error={result?.error} />
      ) : (
        <>
          {data.text == null ? (
            <p className="workspace-note">{tr("二进制或非 UTF-8 文件")}</p>
          ) : !data.text ? (
            <p className="workspace-note">{patch ? tr("没有文本差异") : tr("空文件")}</p>
          ) : !source && !patch && markdown ? (
            <MarkdownBody text={data.text} fileBase={folder} fileRoot={scope.root} />
          ) : patch ? (
            <FilePatch text={data.text} />
          ) : (
            <pre className="workspace-code">{data.text}</pre>
          )}
          {data.truncated && <small className="workspace-note">{tr("已显示前 96 KiB")}</small>}
        </>
      )}
    </div>
  );
}
