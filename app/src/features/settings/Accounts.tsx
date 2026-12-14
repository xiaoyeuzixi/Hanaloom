import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { ChevronDown, Plus, RefreshCw, Search, UsersRound } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { AccountRow, AccountSettings } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { errorMessage } from "../../state/useApplication";
import { QuotaDetails, quotaStates } from "./QuotaDetails";
import "./accounts.css";

const platforms: Record<string, string> = {
  antigravity: "Antigravity",
  antigravity_ide: "Antigravity IDE",
  claude_manager: "Claude",
  codex: "Codex",
  "github-copilot": "GitHub Copilot",
  codebuddy: "CodeBuddy",
  get codebuddy_cn() {
    return tr("CodeBuddy 国内版");
  },
  cursor: "Cursor",
  grok: "Grok",
  kiro: "Kiro",
  minimaxcode: "MiniMax Code",
  qoder: "Qoder",
  get qoder_cn() {
    return tr("Qoder 国内版");
  },
  trae: "Trae",
  get trae_cn() {
    return tr("Trae 国内版");
  },
  trae_solo: "Trae SOLO",
  get trae_solo_cn() {
    return tr("Trae SOLO 国内版");
  },
  windsurf: "Windsurf",
  workbuddy: "WorkBuddy",
  workbuddy_ai: "WorkBuddy AI",
  zcode: "ZCode",
  zed: "Zed",
};
const platformName = (row: AccountRow) => platforms[row.platform] ?? row.platform;

function accountEdit(settings: AccountSettings | undefined, id: string) {
  return {
    name: settings?.labels[id]?.name ?? "",
    tags: settings?.labels[id]?.tags ?? [],
  };
}

export function Accounts() {
  const { accountRows, accountSettings, working, write, configure, setFeedback, run } =
    useIntegrations();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState("all");
  const [adding, setAdding] = useState(false);
  const [alias, setAlias] = useState("");
  const [folder, setFolder] = useState("");
  const [switching, setSwitching] = useState("");
  const [syncing, setSyncing] = useState(true);
  const synced = useRef(false);
  useEffect(() => {
    if (synced.current) return;
    synced.current = true;
    void invoke("accounts_sync", { automatic: true })
      .catch((e: unknown) => setFeedback(errorMessage(e)))
      .finally(() => setSyncing(false));
  }, [setFeedback]);
  const [pending, setPending] = useState<string[]>([]);
  const inflight = useRef(new Set<string>());
  const current = useRef(accountRows);
  current.current = accountRows;
  const refresh = useCallback(
    async (id: string, force: boolean) => {
      if (inflight.current.has(id)) return;
      inflight.current.add(id);
      setPending([...inflight.current]);
      try {
        await invoke("account_refresh", { id, force });
      } catch (error) {
        setFeedback(errorMessage(error));
      } finally {
        inflight.current.delete(id);
        setPending([...inflight.current]);
      }
    },
    [setFeedback],
  );
  const refreshAll = useCallback(
    async (force: boolean) => {
      const available = current.current.filter((row) => row.canQuery);
      // 限制后台读数并发，批量刷新时仍能展开和阅读已有记录。
      for (let i = 0; i < available.length; i += 3)
        await Promise.all(available.slice(i, i + 3).map((row) => refresh(row.id, force)));
    },
    [refresh],
  );
  const sources = accountRows.map((r) => r.id + String(r.canQuery)).join("|");
  useEffect(() => {
    if (!sources) return;
    void refreshAll(false);
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void refreshAll(false);
    }, 60000);
    return () => window.clearInterval(timer);
  }, [sources, refreshAll]);
  const off = (id: string) => accountSettings?.disabled.includes(id) ?? false;
  const visible = accountRows
    .filter((row) => {
      const status = off(row.id)
        ? "disabled"
        : (row.quota?.state ?? (row.canQuery ? "unknown" : "unsupported"));
      return (
        (filter === "all" || status === filter) &&
        [
          row.name,
          row.platform,
          platformName(row),
          row.quota?.identity,
          ...(accountSettings?.labels[row.id]?.tags ?? []),
        ].some((v) => v?.toLowerCase().includes(query.trim().toLowerCase()))
      );
    })
    .sort((a, b) => platformName(a).localeCompare(platformName(b)) || a.name.localeCompare(b.name));
  const add = async () => {
    const name = alias.trim();
    if (!name) return;
    const id = `codex:login:${crypto.randomUUID()}`;
    const result = folder
      ? await configure({
          type: "saveLoginProfile",
          profile: { id, name, directory: folder },
        })
      : await write("account_login", { name }, tr("正在打开官方登录…"));
    if (result) {
      setAdding(false);
      setAlias("");
      setFolder("");
      setFeedback(folder ? tr("登录目录已添加。") : tr("请在官方登录页面完成授权。"));
      if (folder) void refresh(id, true);
    }
  };

  const [editing, setEditing] = useState<{
    id: string;
    original: ReturnType<typeof accountEdit>;
  } | null>(null);
  const refreshLogins = async () => {
    setSyncing(true);
    try {
      await invoke("accounts_sync", { automatic: false });
      await refreshAll(true);
    } catch (e) {
      setFeedback(errorMessage(e));
    } finally {
      setSyncing(false);
    }
  };
  const editingId = editing?.id ?? "";
  const conflict =
    editing !== null &&
    JSON.stringify(accountEdit(accountSettings, editing.id)) !== JSON.stringify(editing.original);
  const unverified = (accountSettings?.profiles ?? []).filter(
    (profile) => !accountRows.some((row) => row.id === profile.id),
  );
  return (
    <section className="accounts-page" aria-label={tr("账号与额度")}>
      <header className="account-heading">
        <h3>{tr("Agent 登录账号")}</h3>
        <div className="account-actions">
          <button
            type="button"
            className="secondary account-refresh"
            aria-label={tr("刷新账号与额度")}
            title={tr("刷新账号与额度")}
            disabled={syncing || pending.length > 0}
            onClick={() => void refreshLogins()}
          >
            <RefreshCw size={15} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="secondary"
            aria-expanded={adding}
            onClick={() => setAdding(!adding)}
          >
            <Plus size={15} aria-hidden="true" /> {tr("添加账号")}
          </button>
        </div>
      </header>
      {adding && (
        <form
          className="account-add"
          onSubmit={(e) => {
            e.preventDefault();
            void add();
          }}
        >
          <label>
            {tr("Codex 账号名称")}
            <input
              autoComplete="off"
              maxLength={80}
              required
              value={alias}
              onChange={(e) => setAlias(e.target.value)}
            />
          </label>
          <div className="account-actions">
            <button type="submit" className="primary" disabled={!!working || !alias.trim()}>
              {folder ? tr("连接目录") : tr("登录 Codex")}
            </button>
            <button
              type="button"
              className="text-button"
              onClick={async () => {
                try {
                  const dir = await open({
                    directory: true,
                    multiple: false,
                    title: tr("选择已登录的 Codex 配置目录"),
                  });
                  if (typeof dir === "string") setFolder(dir);
                } catch (e) {
                  setFeedback(errorMessage(e));
                }
              }}
            >
              {tr("选择已有登录目录")}
            </button>
          </div>
          {folder && <small className="field-hint">{folder}</small>}
        </form>
      )}

      {accountRows.length > 1 && (
        <div className="account-filters">
          <label className="account-search">
            <Search size={15} aria-hidden="true" />
            <input
              type="search"
              aria-label={tr("搜索账号")}
              placeholder={tr("搜索账号或 Agent")}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
          <select
            aria-label={tr("筛选账号状态")}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          >
            <option value="all">{tr("全部状态")}</option>
            <option value="available">{tr("可用")}</option>
            <option value="exhausted">{tr("已用尽")}</option>
            <option value="signedOut">{tr("需要登录")}</option>
            <option value="unknown">{tr("待确认")}</option>
            <option value="unsupported">{tr("未提供额度")}</option>
            <option value="disabled">{tr("已停用")}</option>
          </select>
        </div>
      )}
      <div className="login-list">
        {visible.map((row) => {
          const q = row.quota;
          const disabled = off(row.id);
          const first = q?.amounts[0];
          const platform = platformName(row);
          const profile = accountSettings?.profiles.find((p) => p.id === row.id);
          const status = disabled ? tr("已停用") : q ? quotaStates[q.state] : tr("待查询");
          return (
            <details key={row.id} className="account-row">
              <summary>
                <span className="account-title">
                  <strong>{row.name}</strong>
                  <small>
                    {[platform, q?.identity !== row.name ? q?.identity : "", q?.plan]
                      .filter(Boolean)
                      .join(" · ")}
                  </small>
                </span>
                <span className="account-value">
                  {!disabled && first && (q?.state === "available" || q?.state === "exhausted") && (
                    <strong>
                      {first.remaining} {first.unit}
                    </strong>
                  )}
                  <small data-quota={disabled ? undefined : q?.state}>{status}</small>
                </span>
                <ChevronDown size={15} aria-hidden="true" />
              </summary>
              <div className="account-detail">
                {q && <QuotaDetails quota={q} />}
                <button
                  type="button"
                  className="text-button account-edit"
                  aria-expanded={editingId === row.id}
                  onClick={() =>
                    setEditing(
                      editingId === row.id
                        ? null
                        : {
                            id: row.id,
                            original: accountEdit(accountSettings, row.id),
                          },
                    )
                  }
                >
                  {editingId === row.id ? tr("收起账号设置") : tr("编辑账号设置")}
                </button>
                {editing?.id === row.id && (
                  <>
                    <form
                      className="account-metadata"
                      onSubmit={async (e) => {
                        e.preventDefault();
                        if (conflict) return;
                        const fields = new FormData(e.currentTarget);
                        const next = await configure({
                          type: "setAccountLabel",
                          id: row.id,
                          label: {
                            name: String(fields.get("name") ?? "").trim(),
                            tags: String(fields.get("tags") ?? "")
                              .split(/[,，]/)
                              .map((s) => s.trim())
                              .filter(Boolean),
                          },
                        });
                        if (next) setEditing(null);
                      }}
                    >
                      <label>
                        {tr("别名")}
                        <input name="name" maxLength={80} defaultValue={editing.original.name} />
                      </label>
                      <label>
                        {tr("标签")}
                        <input
                          name="tags"
                          placeholder={tr("多个标签用逗号分开")}
                          defaultValue={editing.original.tags.join("，")}
                        />
                      </label>
                      <button type="submit" className="secondary" disabled={!!working || conflict}>
                        {tr("保存")}
                      </button>
                    </form>
                    {conflict && (
                      <p className="field-hint" role="status">
                        {tr("账号设置已更新。当前输入保留，可收起后重新打开编辑。")}
                      </p>
                    )}
                    <div className="account-actions">
                      {row.canQuery && (
                        <button
                          type="button"
                          className="secondary"
                          disabled={pending.includes(row.id)}
                          onClick={() => void refresh(row.id, true)}
                        >
                          {tr("刷新额度")}
                        </button>
                      )}
                      <button
                        type="button"
                        className="secondary"
                        disabled={!!working}
                        onClick={() =>
                          void configure({
                            type: "setAccountEnabled",
                            id: row.id,
                            enabled: disabled,
                          })
                        }
                      >
                        {disabled ? tr("启用") : tr("停用")}
                      </button>
                      {row.monitorOnly && (
                        <button
                          type="button"
                          className="text-button"
                          disabled={disabled || !!working || q?.state !== "available"}
                          onClick={() => setSwitching(row.id)}
                        >
                          {tr("切换原工具账号")}
                        </button>
                      )}
                      {profile && (
                        <button
                          type="button"
                          className="text-button"
                          disabled={!!working}
                          onClick={() => void configure({ type: "removeLoginProfile", id: row.id })}
                        >
                          {tr("移除绑定")}
                        </button>
                      )}
                    </div>
                    {switching === row.id && (
                      <div className="account-confirm">
                        <p>
                          {tr("将切换")} {platformName(row)}{" "}
                          {tr("的默认账号。该工具可能会重新启动。")}
                        </p>
                        <div className="account-actions">
                          <button
                            type="button"
                            className="secondary"
                            onClick={() => setSwitching("")}
                          >
                            {tr("取消")}
                          </button>
                          <button
                            type="button"
                            className="primary"
                            onClick={async () => {
                              setSwitching("");
                              const status = await run(tr("正在切换账号…"), () =>
                                invoke<string>("account_activate", { id: row.id }),
                              );
                              if (status) setFeedback(status);
                            }}
                          >
                            {tr("确认切换")}
                          </button>
                        </div>
                      </div>
                    )}
                  </>
                )}
              </div>
            </details>
          );
        })}
      </div>
      {!visible.length && (
        <div className="account-empty" role="status">
          <UsersRound size={23} aria-hidden="true" />
          <strong>
            {query || filter !== "all"
              ? tr("没有匹配的账号")
              : syncing
                ? tr("正在查找登录账号…")
                : tr("暂无已登录的 Agent 账号")}
          </strong>
          {!syncing && !query && filter === "all" && (
            <span>{tr("登录 Agent 工具后刷新，或在这里添加 Codex 账号。")}</span>
          )}
        </div>
      )}
      {unverified.length > 0 && (
        <div className="unverified-logins">
          <h4>{tr("尚未识别为独立登录的目录")}</h4>
          <ul>
            {unverified.map(({ id, name }) => (
              <li key={id}>
                <span>{name}</span>
                <div className="account-actions">
                  <button
                    type="button"
                    className="text-button"
                    disabled={pending.includes(id)}
                    onClick={() => void refresh(id, true)}
                  >
                    {pending.includes(id) ? tr("正在核验…") : tr("核验登录")}
                  </button>
                  <button
                    type="button"
                    className="text-button"
                    disabled={!!working}
                    onClick={() => void configure({ type: "removeLoginProfile", id })}
                  >
                    {tr("移除绑定")}
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  );
}
