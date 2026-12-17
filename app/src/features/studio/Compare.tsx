import { ArrowRight, Blend, RefreshCw, RotateCcw, X } from "lucide-react";
import { useEffect, useState } from "react";
import { Modal } from "../../components/Modal";
import type {
  StudioChange,
  StudioFile,
  StudioHunk,
  StudioPick,
  StudioVersion,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { isSnapshot, readStudio, type StudioWrite, versionMeta, versionName } from "./shared";

type Props = {
  sessionId: string;
  versions: StudioVersion[];
  initial: { base: string; source: string };
  write: StudioWrite;
  busy: boolean;
};

export function Compare({ sessionId, versions, initial, write, busy }: Props) {
  const [pair, setPair] = useState(initial);
  const { base, source } = pair;
  const [data, setData] = useState<{ stamp: string; changes: StudioChange[] }>();
  const [path, setPath] = useState("");
  const [file, setFile] = useState<StudioFile>();
  const [picks, setPicks] = useState<StudioPick[]>([]);
  const [title, setTitle] = useState(tr("组合版本"));
  const [error, setError] = useState("");
  const [raw, setRaw] = useState(false);
  const [confirm, setConfirm] = useState(false);
  useEffect(() => {
    let active = true;
    setError("");
    setData(undefined);
    setFile(undefined);
    setPath("");
    if (pair.base === pair.source) return;
    readStudio(sessionId, { kind: "compare", ...pair })
      .then((result) => {
        if (!active || result.kind !== "compare") return;
        setData(result);
        setPath(result.changes[0]?.path ?? "");
      })
      .catch((err) => {
        if (active) setError(errorMessage(err));
      });
    return () => {
      active = false;
    };
  }, [sessionId, pair]);
  useEffect(() => {
    let active = true;
    setFile(undefined);
    if (!path || !data) return;
    readStudio(sessionId, { kind: "inspect", base, source, path })
      .then((result) => {
        if (active && result.kind === "inspect") setFile(result.file);
      })
      .catch((err) => {
        if (active) setError(errorMessage(err));
      });
    return () => {
      active = false;
    };
  }, [sessionId, base, source, path, data]);
  const byId = (id: string) => versions.find((v) => v.id === id);
  const names = versions.map((v) => (
    <option key={v.id} value={v.id}>
      {versionName(v)}
    </option>
  ));
  const options = (
    <>
      <option value="current">{tr("当前项目")}</option>
      {names}
    </>
  );
  const picked = (name: string) => picks.find((p) => p.path === name && p.source === source);
  function toggle(change: StudioChange, hunk?: StudioHunk) {
    const existing = picked(change.path);
    const others = picks.filter((p) => p !== existing);
    const hunks = existing?.hunks ?? [];
    if (!hunk) {
      setPicks(existing && !hunks.length ? others : [...others, { ...change, source, hunks: [] }]);
      return;
    }
    const next = hunks.some((h) => h.start === hunk.start)
      ? hunks.filter((h) => h.start !== hunk.start)
      : [...hunks, hunk];
    setPicks(next.length ? [...others, { ...change, source, hunks: next }] : others);
  }
  const selected = data?.changes.find((c) => c.path === path);
  const html = /\.html?$/i.test(path);
  const left = byId(base);
  const right = byId(source);
  const restore =
    picks.length === 1 &&
    picks[0] &&
    base === "current" &&
    versions.some((v) => v.id === picks[0]?.source && isSnapshot(v))
      ? picks[0]
      : null;
  return (
    <div className="studio-compare">
      <div className="studio-selects">
        <label>
          {tr("以此为底稿")}
          <select
            disabled={busy || picks.length > 0}
            value={base}
            onChange={(e) => setPair({ base: e.target.value, source })}
          >
            {options}
          </select>
          {left && <small>{versionMeta(left)}</small>}
        </label>
        <ArrowRight size={16} />
        <label>
          {tr("从这里选取改动")}
          <select
            disabled={busy}
            value={source}
            onChange={(e) => setPair({ base, source: e.target.value })}
          >
            {options}
          </select>
          {right && <small>{versionMeta(right)}</small>}
        </label>
        <button
          type="button"
          className="icon-button"
          title={tr("重新对比")}
          aria-label={tr("重新对比")}
          onClick={() => {
            setPair({ ...pair });
            setPicks([]);
          }}
        >
          <RefreshCw size={15} />
        </button>
      </div>
      {error && (
        <p role="alert" className="studio-error">
          {error}
        </p>
      )}
      {base === source ? (
        <p>{tr("请选择两个不同的版本。")}</p>
      ) : !data ? (
        !error && <p>{tr("正在比对文件…")}</p>
      ) : data.changes.length === 0 ? (
        <p>{tr("两个版本的文件内容相同。")}</p>
      ) : (
        <div className="studio-diff">
          <div className="studio-files">
            {data.changes.map((c) => {
              const selected = picked(c.path);
              return (
                <div key={c.path} data-current={c.path === path}>
                  <input
                    type="checkbox"
                    disabled={busy}
                    checked={!!selected && !selected.hunks.length}
                    aria-label={tr("选用整个文件 {0}", c.path)}
                    onChange={() => toggle(c)}
                  />
                  <button
                    type="button"
                    title={c.path}
                    onClick={() => {
                      setPath(c.path);
                      setError("");
                    }}
                  >
                    <span
                      data-change={c.before === null ? "add" : c.after === null ? "remove" : "edit"}
                    >
                      {c.before === null ? "+" : c.after === null ? "−" : "~"}
                    </span>
                    {c.path}
                    {!!selected?.hunks.length && ` · ${selected.hunks.length}`}
                  </button>
                </div>
              );
            })}
          </div>
          <div className="studio-detail">
            <div className="studio-file-title">
              <strong>{path}</strong>
              {html && (
                <button type="button" className="text-button" onClick={() => setRaw(!raw)}>
                  {raw ? tr("静态预览") : tr("源代码")}
                </button>
              )}
            </div>
            {file && selected && (
              <>
                <div className="studio-pair">
                  <Preview
                    text={file.before}
                    image={file.leftImage}
                    present={selected.before !== null}
                    html={html && !raw}
                    label={tr("底稿预览")}
                  />
                  <Preview
                    text={file.after}
                    image={file.rightImage}
                    present={selected.after !== null}
                    html={html && !raw}
                    label={tr("改动预览")}
                  />
                </div>
                {file.hunks.length > 0 && (
                  <div className="studio-hunks">
                    <small>{tr("按片段选取，也可以在左侧勾选整个文件。")}</small>
                    {file.hunks.map((h) => (
                      <label key={h.start}>
                        <input
                          type="checkbox"
                          disabled={busy}
                          aria-label={tr("选取第 {0} 行的改动", h.start + 1)}
                          checked={!!picked(path)?.hunks.some((v) => v.start === h.start)}
                          onChange={() => toggle(selected, h)}
                        />
                        <span>{h.start + 1}</span>
                        <div>
                          {h.before && <pre data-change="remove">− {h.before}</pre>}
                          {h.after && <pre data-change="add">+ {h.after}</pre>}
                        </div>
                      </label>
                    ))}
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      )}
      {!!picks.length && (
        <div className="studio-picks">
          {picks.map((p) => {
            const v = byId(p.source);
            return (
              <button
                type="button"
                disabled={busy}
                key={`${p.source}/${p.path}`}
                onClick={() => setPicks(picks.filter((q) => p !== q))}
              >
                <span>
                  {v ? versionName(v) : tr("当前项目")} · {p.path}{" "}
                  {p.hunks.length ? tr("{0} 个片段", p.hunks.length) : ""}
                </span>
                <X size={12} />
              </button>
            );
          })}
        </div>
      )}
      <div className="studio-save">
        {restore && (
          <button
            type="button"
            className="secondary"
            disabled={busy || !data}
            onClick={() => setConfirm(true)}
          >
            {tr("还原到当前项目")}
          </button>
        )}
        {confirm && restore && data && (
          <Modal
            title={tr("还原选中的改动")}
            icon={RotateCcw}
            tone="warning"
            onClose={() => setConfirm(false)}
          >
            <p className="dialog-body">
              {restore.after === null
                ? tr("这会从当前项目移除 {0}，还原前会先保存节点。", restore.path)
                : tr("仅替换 {0} 中所选内容，先保存还原前节点。", restore.path)}
            </p>
            <footer className="modal-actions">
              <button type="button" className="secondary" onClick={() => setConfirm(false)}>
                {tr("取消")}
              </button>
              <button
                type="button"
                className="primary"
                disabled={busy}
                onClick={() => {
                  setConfirm(false);
                  void write({ kind: "restore", pick: restore, stamp: data.stamp });
                }}
              >
                {tr("确认还原")}
              </button>
            </footer>
          </Modal>
        )}
        <input
          value={title}
          disabled={busy}
          maxLength={120}
          aria-label={tr("新版本名称")}
          onChange={(e) => setTitle(e.target.value)}
        />
        <button
          type="button"
          className="primary"
          disabled={busy || !data || !picks.length || !title.trim()}
          onClick={() => {
            if (data) void write({ kind: "combine", base, title, stamp: data.stamp, picks });
          }}
        >
          <Blend size={16} />
          {tr("组合为新版本")}
        </button>
      </div>
    </div>
  );
}

function Preview({
  text,
  image,
  present,
  html,
  label,
}: {
  text: string | null;
  image: string | null;
  present: boolean;
  html: boolean;
  label: string;
}) {
  if (image) return <img src={image} alt={label} />;
  if (text === null)
    return <small>{present ? tr("二进制或大文件，可整份选用。") : tr("此版本没有该文件")}</small>;
  if (html) {
    // 无脚本、无来源权限、无网络。只预览静态排版，绝不在主窗口中执行项目代码。
    const policy = `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action 'none'; base-uri 'none'">`;
    return <iframe title={label} sandbox="" referrerPolicy="no-referrer" srcDoc={policy + text} />;
  }
  return <pre>{text}</pre>;
}
