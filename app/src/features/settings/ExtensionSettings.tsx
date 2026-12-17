import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { BookOpen, Cable, Plus, Trash2 } from "lucide-react";
import { useRef, useState } from "react";
import { Modal } from "../../components/Modal";
import type { ExtensionEntry, ExtensionKind, Snapshot } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { skillVersionLabel } from "../../state/skillVersions";
import { errorMessage } from "../../state/useApplication";
import { SkillList } from "./SkillList";
import { LocalSkills, PackageSource } from "./SkillSources";
import "./extensions.css";

const sections = {
  mcp: {
    get title() {
      return tr("供 Agent 调用的服务");
    },
    get add() {
      return tr("添加服务");
    },
    get empty() {
      return tr("还没有 MCP 服务");
    },
    get hint() {
      return tr("启用后，Agent 可以按需调用服务提供的工具。");
    },
    icon: Cable,
  },
  skill: {
    get title() {
      return tr("技能");
    },
    get add() {
      return tr("安装技能");
    },
    get empty() {
      return tr("还没有安装技能");
    },
    get hint() {
      return tr("启用后，可在会话的 Agent 设置里选择技能。");
    },
    icon: BookOpen,
  },
} as const;

export function ExtensionSettings({
  kind,
  revision,
  accept,
}: {
  kind: ExtensionKind;
  revision: number;
  accept: (s: Snapshot) => void;
}) {
  const { extensions } = useIntegrations();
  const items = extensions.filter((e) => e.kind === kind);
  const section = sections[kind];
  const [adding, setAdding] = useState(false);
  const [pending, setPending] = useState("");
  const [notice, setNotice] = useState("");
  const [removal, setRemoval] = useState<{ targets: ExtensionEntry[]; revision: number }>();
  const lock = useRef(false);
  async function act(label: string, operation: () => Promise<void>) {
    if (lock.current) return;
    lock.current = true;
    setPending(label);
    setNotice("");
    try {
      await operation();
    } catch (e) {
      setNotice(errorMessage(e));
    } finally {
      lock.current = false;
      setPending("");
    }
  }
  async function install(path: string, source: "local" | "github" = "local") {
    await act(tr("正在安装"), async () => {
      const [next, id] = await (source === "github"
        ? invoke<[Snapshot, string]>("skill_import_github", { url: path })
        : invoke<[Snapshot, string]>("extension_import", { kind, path }));
      accept(next);
      setAdding(false);
      const item = next.extensions.find((e) => e.id === id);
      if (item) {
        const installed = items.some((e) => e.id === id);
        const newVersion = !installed && items.some((e) => e.name === item.name);
        const version = skillVersionLabel(item, next.extensions);
        const status = installed ? tr("已安装") : tr("已添加");
        const switchHint = newVersion ? tr("。可在 Agent 设置中选择此版本。") : "";
        setNotice(
          tr(
            "{0}「{1}」 · {2}{3}{4}",
            status,
            item.name,
            version,
            item.enabled ? "" : tr(" · 已停用"),
            switchHint,
          ),
        );
      }
    });
  }
  const toggle = (item: ExtensionEntry, enabled: boolean) =>
    act(tr("正在保存"), async () => {
      accept(await invoke<Snapshot>("extension_change", { id: item.id, revision, enabled }));
      setNotice(tr("已{0}「{1}」", enabled ? tr("启用") : tr("停用"), item.name));
    });
  function askToRemove(targets: ExtensionEntry[]) {
    setNotice("");
    setRemoval({ targets, revision });
  }
  function remove() {
    if (!removal?.targets[0]) return;
    const { targets, revision } = removal;
    const first = removal.targets[0];
    void act(tr("正在移除"), async () => {
      const ids = targets.map((item) => item.id);
      const next = await (kind === "skill"
        ? invoke<Snapshot>("skill_remove_many", { ids, revision })
        : invoke<Snapshot>("extension_change", { id: first.id, enabled: null, revision }));
      accept(next);
      setRemoval(undefined);
      setNotice(
        targets.length === 1
          ? tr("已移除「{0}」", first.name)
          : tr("已移除 {0} 个技能", ids.length),
      );
    });
  }
  return (
    <section className="extension-settings" aria-label={tr("{0}设置", section.title)}>
      <header className="extension-heading">
        <div>
          <h3>{section.title}</h3>
          <p>{section.hint}</p>
        </div>
        {!adding && (
          <button
            type="button"
            className="secondary"
            disabled={!!pending}
            onClick={() => {
              setNotice("");
              setAdding(true);
            }}
          >
            <Plus size={15} />
            {section.add}
          </button>
        )}
      </header>
      <p className="extension-status" role="status">
        {!removal && (pending || notice)}
      </p>
      {adding && kind === "skill" && (
        <PackageSource busy={!!pending} install={install} cancel={() => setAdding(false)} />
      )}
      {adding && kind === "mcp" && (
        <McpForm
          busy={!!pending}
          cancel={() => setAdding(false)}
          submit={(name, config) =>
            act(tr("正在连接并读取工具"), async () => {
              accept(await invoke<Snapshot>("extension_connect", { name, config }));
              setAdding(false);
              setNotice(tr("已连接。"));
            })
          }
        />
      )}
      {kind !== "skill" && !items.length && !adding && (
        <div className="extension-empty">
          <section.icon size={23} strokeWidth={1.5} />
          <p>{section.empty}</p>
        </div>
      )}
      <div className="installed-extensions">
        <SkillList
          title={kind === "skill" ? tr("已添加到 {0}", __APP_NAME__) : undefined}
          items={items}
          busy={!!pending}
          action={tr("批量移除")}
          apply={askToRemove}
        >
          {(item, rowId) => {
            const version = kind === "skill" ? skillVersionLabel(item, items) : item.version;
            return (
              <>
                <div className="extension-info">
                  <strong>
                    {kind === "skill" ? <label htmlFor={rowId}>{item.name}</label> : item.name}
                  </strong>
                  <small id={`${rowId}-detail`}>
                    {version} · {item.enabled ? tr("已启用") : tr("已停用")}
                    {kind === "skill" &&
                      !!item.fileCount &&
                      tr(" · {0} 个配套文件", item.fileCount)}
                  </small>
                  {(item.description || item.sourceUrl) && (
                    <details className="extension-description">
                      <summary>{tr("说明")}</summary>
                      {item.description && <p>{item.description}</p>}
                      {item.sourceUrl && (
                        <button
                          type="button"
                          className="text-button"
                          onClick={() => {
                            if (item.sourceUrl) {
                              void openUrl(item.sourceUrl).catch((e: unknown) =>
                                setNotice(errorMessage(e)),
                              );
                            }
                          }}
                        >
                          {tr("GitHub 来源")}
                        </button>
                      )}
                    </details>
                  )}
                </div>
                <div className="extension-item-actions">
                  {kind === "mcp" && item.enabled && (
                    <button
                      type="button"
                      className="text-button"
                      disabled={!!pending}
                      onClick={() =>
                        act(tr("正在检测"), async () => {
                          const n = await invoke<number>("extension_probe", { id: item.id });
                          setNotice(tr("{0} 连接正常，发现 {1} 个工具。", item.name, n));
                        })
                      }
                    >
                      {tr("检测连接")}
                    </button>
                  )}
                  <button
                    type="button"
                    className="text-button"
                    disabled={!!pending}
                    onClick={() => toggle(item, !item.enabled)}
                  >
                    {item.enabled ? tr("停用") : tr("启用")}
                  </button>
                  <button
                    type="button"
                    className="text-button"
                    disabled={!!pending}
                    onClick={() => askToRemove([item])}
                  >
                    {tr("移除")}
                  </button>
                </div>
                {kind === "mcp" && item.tools.length > 0 && (
                  <details>
                    <summary>
                      {item.tools.length} {tr("个工具")}
                    </summary>
                    <ul>
                      {item.tools.map((t) => (
                        <li key={t.name}>
                          <strong>{t.name}</strong> · {t.readOnly ? tr("只读") : tr("需要完全权限")}
                          {t.description && <small>{t.description}</small>}
                        </li>
                      ))}
                    </ul>
                  </details>
                )}
              </>
            );
          }}
        </SkillList>
      </div>
      {removal && (
        <Modal
          icon={Trash2}
          tone="danger"
          title={
            kind === "skill"
              ? tr("移除 {0} 个技能？", removal.targets.length)
              : tr("移除 MCP 服务？")
          }
          onClose={() => {
            if (!pending) setRemoval(undefined);
          }}
        >
          <div className="dialog-body">
            <ul className="deletion-scope">
              {removal.targets.map((item) => (
                <li key={item.id}>
                  {item.name}
                  {kind === "skill" && ` · ${skillVersionLabel(item, items)}`}
                </li>
              ))}
            </ul>
            {kind === "skill" && (
              <p>
                {tr("只移除")} {__APP_NAME__}{" "}
                {tr("内的副本，原始文件会保留。已绑定这些技能的成员需要重新选择技能。")}
              </p>
            )}
            {notice && <p role="alert">{notice}</p>}
          </div>
          <footer className="modal-actions">
            <button
              type="button"
              className="secondary"
              disabled={!!pending}
              onClick={() => setRemoval(undefined)}
            >
              {tr("取消")}
            </button>
            <button
              type="button"
              className="primary destructive"
              disabled={!!pending}
              onClick={remove}
            >
              {pending || tr("确认移除")}
            </button>
          </footer>
        </Modal>
      )}
      {kind === "skill" && <LocalSkills installed={items} busy={!!pending} install={install} />}
    </section>
  );
}

function McpForm({
  busy,
  cancel,
  submit,
}: {
  busy: boolean;
  cancel: () => void;
  submit: (name: string, config: object) => Promise<void>;
}) {
  const [mode, setMode] = useState<"http" | "stdio">("http");
  const [problem, setProblem] = useState("");
  return (
    <form
      className="extension-form"
      onSubmit={(event) => {
        event.preventDefault();
        const data = new FormData(event.currentTarget);
        const get = (k: string) => String(data.get(k) ?? "");
        const name = get("name").trim();
        setProblem("");
        if (mode === "http") {
          void submit(name, {
            transport: "http",
            url: get("url").trim(),
            bearer: get("bearer") || null,
          });
          return;
        }
        let env: unknown;
        try {
          env = JSON.parse(get("env") || "{}");
        } catch {
          setProblem(tr("环境变量需填写 JSON 对象。"));
          return;
        }
        if (
          !env ||
          typeof env !== "object" ||
          Array.isArray(env) ||
          Object.values(env).some((v) => typeof v !== "string")
        ) {
          setProblem(tr("环境变量的名称和值都需要是文本。"));
          return;
        }
        void submit(name, {
          transport: "stdio",
          command: get("command").trim(),
          args: get("args").split(/\r?\n/).filter(Boolean),
          env,
        });
      }}
    >
      <label>
        {tr("服务名称")}
        <input name="name" required maxLength={80} autoComplete="off" />
      </label>
      <fieldset className="theme-choices" aria-label={tr("连接方式")}>
        {(["http", "stdio"] as const).map((v) => (
          <button
            type="button"
            key={v}
            disabled={busy}
            aria-pressed={mode === v}
            onClick={() => setMode(v)}
          >
            {v === "http" ? tr("远程 HTTP") : tr("本地程序")}
          </button>
        ))}
      </fieldset>
      {mode === "http" ? (
        <>
          <label>
            {tr("服务地址")}
            <input name="url" type="url" required placeholder="https://example.com/mcp" />
          </label>
          <details>
            <summary>{tr("认证")}</summary>
            <label>
              {tr("Bearer 密钥")}
              <input name="bearer" type="password" autoComplete="off" />
            </label>
          </details>
        </>
      ) : (
        <>
          <label>
            {tr("启动程序")}
            <input name="command" required placeholder={tr("可执行程序名称或完整路径")} />
          </label>
          <label>
            {tr("启动参数")}
            <textarea name="args" rows={2} placeholder={tr("每行一个参数")} />
          </label>
          <details>
            <summary>{tr("环境变量")}</summary>
            <label>
              {tr("变量 JSON")}
              <textarea
                name="env"
                rows={2}
                spellCheck={false}
                autoComplete="off"
                placeholder="{}"
              />
            </label>
          </details>
          <small>{tr("连接时会在本机启动该程序。")}</small>
        </>
      )}
      {problem && <p role="alert">{problem}</p>}
      <div className="modal-actions">
        <button type="button" className="secondary" disabled={busy} onClick={cancel}>
          {tr("取消")}
        </button>
        <button type="submit" className="primary" disabled={busy}>
          {tr("连接并保存")}
        </button>
      </div>
    </form>
  );
}
