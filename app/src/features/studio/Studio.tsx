import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowUpRight,
  Bookmark,
  Columns2,
  History,
  Layers3,
  MessagesSquare,
  Plus,
  RefreshCw,
  X,
} from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Modal } from "../../components/Modal";
import type {
  DecisionDraft,
  Member,
  Session,
  Snapshot,
  StudioChoice,
  StudioQuery,
  StudioReceipt,
  StudioVersion,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { nativeText } from "../../nativeText";
import { errorMessage } from "../../state/useApplication";
import { ModelPicker } from "../team/ModelPicker";
import { Analysis } from "./Analysis";
import { Compare } from "./Compare";
import { Decisions, useDecisions } from "./Decisions";
import { isSnapshot, readStudio, type StudioWrite, versionMeta, versionName } from "./shared";
import { Timeline } from "./Timeline";
import "./studio.css";

type Props = { snapshot: Snapshot; sessionId: string; openSession: (id: string) => void };

export function StudioButton(props: Props) {
  const [shown, setShown] = useState<"default" | "analysis">();
  const session = props.snapshot.sessions.find((s) => s.id === props.sessionId);
  const memory = useDecisions(session?.id);
  useEffect(() => {
    function show(event: Event) {
      if ((event as CustomEvent<string>).detail === props.sessionId) setShown("analysis");
    }
    window.addEventListener("studio-analysis", show);
    return () => window.removeEventListener("studio-analysis", show);
  }, [props.sessionId]);
  if (!session || session.archived) return null;
  const total = memory.count + Object.values(memory.reminders).reduce((a, b) => a + b, 0);
  const label = total ? tr("创作工作台，{0} 条决策需要复查", total) : tr("创作工作台");
  return (
    <>
      <button
        type="button"
        className="icon-button studio-trigger"
        title={label}
        aria-label={label}
        onClick={() => {
          memory.refresh();
          setShown("default");
        }}
      >
        <Layers3 size={18} />
        {!!total && <span />}
      </button>
      {shown && (
        <Studio
          {...props}
          memory={memory}
          key={session.id}
          session={session}
          initial={shown}
          close={() => setShown(undefined)}
        />
      )}
    </>
  );
}

type Tab = "versions" | "create" | "compare" | "history" | "decisions" | "analysis";

function Studio({
  snapshot,
  session,
  memory,
  initial,
  openSession,
  close,
}: Props & {
  session: Session;
  initial: "default" | "analysis";
  close: () => void;
  memory: ReturnType<typeof useDecisions>;
}) {
  const team = snapshot.tasks.some((t) => t.sessionId === session.id && t.mode !== "single");
  const [tab, setTab] = useState<Tab>(
    initial === "analysis" && team
      ? "analysis"
      : memory.count
        ? "decisions"
        : team
          ? "analysis"
          : !session.projectId
            ? "decisions"
            : "versions",
  );
  const [seed, setSeed] = useState<Partial<DecisionDraft>>();
  const [originalRun, setOriginalRun] = useState<string>();
  const [inspectRun, setInspectRun] = useState<string>();
  const otherSessions = snapshot.sessions.flatMap((s) => {
    const count = memory.reminders[s.id];
    return count && !s.archived ? [{ id: s.id, title: s.title, count }] : [];
  });
  const [versions, setVersions] = useState<StudioVersion[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [pair, setPair] = useState({ base: "current", source: "" });
  const [listing, setListing] = useState<StudioQuery>({ kind: "versions" });
  const refresh = useCallback(() => setListing({ kind: "versions" }), []);
  const member = session.members[0];
  const project = snapshot.projects.find((p) => p.id === session.projectId);
  const works = versions.filter((v) => !isSnapshot(v) || v.kind === "baseline");
  useEffect(() => {
    let alive = true;
    const off = listen<string>("studio-changed", ({ payload }) => {
      if (alive && session.id === payload) refresh();
    });
    const files = listen<string>("workspace-changed", ({ payload }) => {
      if (alive && session.id === payload) refresh();
    });
    return () => {
      alive = false;
      void off.then((fn) => fn()).catch(() => {});
      void files.then((fn) => fn()).catch(() => {});
    };
  }, [refresh, session.id]);
  useEffect(() => {
    let active = true;
    let timer: number | undefined;
    readStudio(session.id, listing)
      .then((data) => {
        if (!active || data.kind !== "versions") return;
        setVersions(data.versions);
        setLoaded(true);
        if (data.versions.some((v) => v.status === "running" || v.status === "cancelling")) {
          timer = window.setTimeout(refresh, 2400);
        }
      })
      .catch((err) => {
        if (active) setError(errorMessage(err));
      });
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [session.id, listing, refresh]);
  const write: StudioWrite = async (action) => {
    if (busy) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const result = await invoke<StudioReceipt>("studio_write", {
        sessionId: session.id,
        expectedRevision: snapshot.revision,
        action,
      });
      refresh();
      if (action.kind === "revisit") {
        close();
        return result;
      }
      if (action.kind === "remember" || action.kind === "acknowledge" || action.kind === "forget") {
        memory.refresh();
        setNotice(
          action.kind === "acknowledge"
            ? tr("已保留原决定。")
            : action.kind === "forget"
              ? tr("已删除决策。")
              : tr("已保存决策。"),
        );
        setTab("decisions");
        return result;
      }
      if (result.failures.length)
        setError(tr("部分版本未能启动，已保留副本。打开对应会话可继续。"));
      else if (
        action.kind === "track" ||
        action.kind === "checkpoint" ||
        action.kind === "restore"
      ) {
        setNotice(
          action.kind === "track"
            ? tr("已更新此项目的自动保存设置。")
            : action.kind === "restore"
              ? tr("已还原所选改动，并保存还原前节点。")
              : tr("已保存项目节点。"),
        );
        setTab("history");
        return result;
      } else
        setNotice(
          action.kind === "parallel"
            ? tr("已在独立目录启动 {0} 个版本。", result.sessions.length)
            : tr("已另存新版本，原文件保持不变。"),
        );
      setTab("versions");
      return result;
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  function compare(v: StudioVersion, current = false) {
    setError("");
    setNotice("");
    setPair({
      base:
        !current && versions.some((a) => a.id === v.parent) ? (v.parent ?? "current") : "current",
      source: v.id,
    });
    setTab("compare");
  }
  return (
    <Modal
      className="studio"
      title={tr("创作工作台")}
      status={busy ? tr("正在准备版本…") : (project?.name ?? session.title)}
      onClose={() => {
        if (!busy) close();
      }}
    >
      <div className="studio-nav">
        <button
          type="button"
          disabled={busy}
          aria-pressed={tab === "versions" || tab === "compare"}
          onClick={() => {
            setTab("versions");
            setError("");
            setNotice("");
          }}
        >
          <Layers3 size={15} />
          {tr("作品版本")}
        </button>
        {project && member && (
          <button
            type="button"
            disabled={busy}
            aria-pressed={tab === "create"}
            onClick={() => {
              setTab("create");
              setError("");
              setNotice("");
            }}
          >
            <Plus size={15} />
            {tr("平行创作")}
          </button>
        )}
        {project && (
          <button
            type="button"
            disabled={busy}
            aria-pressed={tab === "history"}
            onClick={() => {
              setTab("history");
              setError("");
              setNotice("");
            }}
          >
            <History size={15} />
            {tr("时间旅行")}
          </button>
        )}
        <button
          type="button"
          disabled={busy}
          aria-pressed={tab === "decisions"}
          onClick={() => {
            setTab("decisions");
            setError("");
            setNotice("");
            memory.refresh();
          }}
        >
          <Bookmark size={15} />
          {tr("决策记忆")}
          {!!(memory.count + otherSessions.length) &&
            ` · ${memory.count + otherSessions.reduce((a, b) => a + b.count, 0)}`}
        </button>
        {team && (
          <button
            type="button"
            disabled={busy}
            aria-pressed={tab === "analysis"}
            onClick={() => {
              setTab("analysis");
              setInspectRun(undefined);
              setError("");
              setNotice("");
            }}
          >
            <MessagesSquare size={15} />
            {tr("分歧分析")}
          </button>
        )}
        <button
          type="button"
          className="icon-button"
          aria-label={tr("刷新")}
          title={tr("刷新")}
          disabled={busy}
          onClick={() => {
            refresh();
            memory.refresh();
          }}
        >
          <RefreshCw size={15} />
        </button>
      </div>
      {(error || notice) && (
        <div className="studio-notice" data-error={!!error} role="status">
          {error || notice}
        </div>
      )}
      <div className="studio-body">
        {tab === "analysis" && team && (
          <Analysis
            sessionId={session.id}
            refresh={listing}
            initialRun={inspectRun}
            remember={(draft, runId) => {
              setSeed(draft);
              setOriginalRun(runId);
              setTab("decisions");
              setNotice("");
              setError("");
            }}
          />
        )}
        {tab === "decisions" && (
          <Decisions
            memory={memory}
            project={!!project}
            team={team}
            busy={busy}
            write={write}
            seed={seed}
            originalRun={originalRun}
            clearSeed={() => {
              setSeed(undefined);
              setOriginalRun(undefined);
            }}
            inspect={(id) => {
              setInspectRun(id);
              setTab("analysis");
              setNotice("");
              setError("");
            }}
            otherSessions={otherSessions}
            jump={(id) => {
              close();
              openSession(id);
            }}
          />
        )}
        {tab === "history" && (
          <Timeline
            sessionId={session.id}
            versions={versions}
            busy={busy}
            write={write}
            compare={compare}
          />
        )}
        {tab === "create" && member && <Parallel member={member} busy={busy} write={write} />}
        {tab === "compare" && (
          <Compare
            sessionId={session.id}
            versions={versions}
            initial={pair}
            write={write}
            busy={busy}
          />
        )}
        {tab === "versions" && (
          <>
            {loaded && !works.length && (
              <div className="studio-empty">
                <span>
                  <Columns2 size={27} strokeWidth={1.5} />
                </span>
                <h3>{tr("同一个起点，试试不同的方向")}</h3>
                <p>
                  {project
                    ? tr(
                        "让模型分别在项目副本里创作。并排查看结果，选出喜欢的文件或片段，组合成一个新版本。",
                      )
                    : tr("为会话关联项目后，即可从同一份文件开始平行创作。")}
                </p>
                {project && member && (
                  <button type="button" className="primary" onClick={() => setTab("create")}>
                    <Plus size={16} />
                    {tr("新建平行创作")}
                  </button>
                )}
              </div>
            )}
            {!!works.length && (
              <div className="studio-versions">
                {works.map((v) => (
                  <article key={v.id}>
                    <div>
                      <strong>{versionName(v)}</strong>
                      <small>{versionMeta(v)}</small>
                      {v.error && <p className="studio-error">{nativeText(v.error)}</p>}
                    </div>
                    <div className="studio-actions">
                      <button type="button" className="secondary" onClick={() => compare(v)}>
                        <Columns2 size={15} />
                        {tr("对比与组合")}
                      </button>
                      {v.child && (
                        <button
                          type="button"
                          className="text-button"
                          onClick={() => {
                            if (v.child) {
                              close();
                              openSession(v.child);
                            }
                          }}
                        >
                          {tr("打开会话")}
                          <ArrowUpRight size={14} />
                        </button>
                      )}
                    </div>
                  </article>
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </Modal>
  );
}

function choice(member?: Member) {
  return {
    key: crypto.randomUUID(),
    model: member?.model ?? null,
    nativeModel: member?.nativeModel ?? null,
    direction: "",
  };
}

function Parallel({ member, busy, write }: { member: Member; busy: boolean; write: StudioWrite }) {
  const [goal, setGoal] = useState("");
  const [choices, setChoices] = useState(() => [choice(member), choice()]);
  function patch(key: string, fields: Partial<StudioChoice>) {
    setChoices((list) => list.map((c) => (c.key === key ? { ...c, ...fields } : c)));
  }
  return (
    <form
      className="studio-create"
      onSubmit={(e) => {
        e.preventDefault();
        void write({
          kind: "parallel",
          goal,
          choices: choices.map(({ model, nativeModel, direction }) => ({
            model,
            nativeModel,
            direction,
          })),
        });
      }}
    >
      <label>
        {tr("共同任务")}
        <textarea
          required
          disabled={busy}
          rows={4}
          value={goal}
          onChange={(e) => setGoal(e.target.value)}
          placeholder={tr("描述希望所有版本完成的内容…")}
        />
      </label>
      {choices.map((c, i) => (
        <div className="studio-choice" key={c.key}>
          <span>{i + 1}</span>
          <ModelPicker
            label={c.model?.modelId ?? c.nativeModel?.modelId ?? tr("版本 {0} 的模型", i + 1)}
            member={{ ...member, model: c.model, nativeModel: c.nativeModel }}
            disabled={busy}
            onSelect={(value) => patch(c.key, value)}
          />
          <input
            disabled={busy}
            value={c.direction}
            onChange={(e) => patch(c.key, { direction: e.target.value })}
            aria-label={tr("版本 {0} 的方向", i + 1)}
            placeholder={tr("仅此版本的要求（可选）")}
          />
          <button
            type="button"
            className="icon-button"
            aria-label={tr("移除版本")}
            disabled={busy || choices.length <= 2}
            onClick={() => setChoices(choices.filter((v) => v.key !== c.key))}
          >
            <X size={15} />
          </button>
        </div>
      ))}
      <button
        type="button"
        className="text-button"
        disabled={busy}
        onClick={() => setChoices([...choices, choice()])}
      >
        <Plus size={15} />
        {tr("添加版本")}
      </button>
      <p>
        {tr(
          "每个模型会获得独立副本的工作区写权限，原项目保持不变。复制时跳过依赖、常见密钥文件和 Git 忽略的未跟踪文件。",
        )}
      </p>
      <button
        type="submit"
        className="primary"
        disabled={busy || !goal.trim() || choices.some((v) => !v.model && !v.nativeModel)}
      >
        {tr("启动 {0} 个版本", choices.length)}
      </button>
    </form>
  );
}
