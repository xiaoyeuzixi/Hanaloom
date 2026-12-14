import { invoke } from "@tauri-apps/api/core";
import { Search } from "lucide-react";
import { useState } from "react";
import type { SearchConnection, SearchProvider, Snapshot } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { searchNames } from "../../state/search";
import { errorMessage } from "../../state/useApplication";

type SearchDraft = {
  connectionId: string | null;
  provider: SearchProvider;
  address: string;
  key: string;
  clearKey: boolean;
};

export function WebSearch({
  connection,
  revision,
  accept,
}: {
  connection: SearchConnection | null;
  revision: number;
  accept: (state: Snapshot) => void;
}) {
  const [draft, setDraft] = useState<SearchDraft | null>(null);
  const [feedback, setFeedback] = useState<{ connectionId: string | null; text: string } | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const connectionId = connection?.id ?? null;
  const form = draft ?? {
    connectionId,
    provider: connection?.provider ?? "mwmbl",
    address: connection?.endpoint ?? "",
    key: "",
    clearKey: false,
  };
  const { provider, address, key, clearKey } = form;
  const changed = !!draft && draft.connectionId !== connectionId;
  const notice = changed
    ? tr("搜索服务已在其他入口更新。载入当前设置后可继续编辑。")
    : feedback?.connectionId === connectionId
      ? feedback.text
      : "";
  const current =
    !changed &&
    connection?.provider === provider &&
    (provider === "mwmbl" || connection.endpoint === address) &&
    !key &&
    !clearKey;
  async function submit(action: "save" | "verify" | "remove") {
    if (busy || changed) return;
    setBusy(true);
    setFeedback(null);
    try {
      const state =
        action === "verify"
          ? await invoke<Snapshot>("search_verify", { connectionId: connection?.id })
          : await invoke<Snapshot>("search_save", {
              expectedRevision: revision,
              settings:
                action === "remove"
                  ? null
                  : { provider, baseUrl: address, key: key || null, clearKey },
            });
      accept(state);
      setDraft(null);
      setFeedback({
        connectionId: state.search?.id ?? null,
        text:
          action === "verify"
            ? tr("已取得真实网页来源。")
            : action === "save"
              ? tr("已保存搜索服务。")
              : tr("已移除搜索服务。"),
      });
    } catch (e) {
      setFeedback({ connectionId, text: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="web-search-card" aria-labelledby="web-search-title">
      <header className="web-search-heading">
        <span className="web-search-icon" aria-hidden="true">
          <Search size={16} />
        </span>
        <div>
          <h3 id="web-search-title">{tr("网页搜索")}</h3>
          <p>{tr("Agent 需要联网时自动使用。")}</p>
        </div>
        <small className="web-search-state">
          {current
            ? connection.verifiedAt
              ? tr("已验证")
              : tr("待验证")
            : !connection && provider === "mwmbl"
              ? tr("默认服务")
              : tr("未保存")}
        </small>
      </header>
      <div className="web-search-settings">
        <label className="search-provider-select">
          <span>{tr("搜索服务")}</span>
          <select
            value={provider}
            disabled={busy}
            onChange={(e) => {
              const p = e.target.value as SearchProvider;
              setDraft({
                ...form,
                provider: p,
                address: p === connection?.provider ? connection.endpoint : "",
                key: "",
                clearKey: false,
              });
              setFeedback(null);
            }}
          >
            {Object.entries(searchNames).map(([id, name]) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
          </select>
        </label>
        {provider !== "mwmbl" && (
          <div className="search-provider-fields">
            <label>
              {tr("服务地址")}
              <input
                type="url"
                value={address}
                placeholder={
                  provider === "deepseek"
                    ? "https://api.deepseek.com"
                    : "https://search.example.org"
                }
                onChange={(e) => setDraft({ ...form, address: e.target.value })}
                disabled={busy}
              />
            </label>
            <label>
              {provider === "deepseek" ? tr("搜索密钥") : tr("访问密钥（可选）")}
              <input
                value={key}
                type="password"
                autoComplete="new-password"
                placeholder={
                  connection?.credentialId &&
                  provider === connection.provider &&
                  address === connection.endpoint
                    ? tr("已保存密钥")
                    : tr("输入搜索服务密钥")
                }
                onChange={(e) => setDraft({ ...form, key: e.target.value, clearKey: false })}
                disabled={busy}
              />
            </label>
            {provider === "searxng" &&
              connection?.provider === provider &&
              connection.credentialId && (
                <label className="check-label">
                  <input
                    type="checkbox"
                    disabled={busy}
                    checked={clearKey}
                    onChange={(e) => setDraft({ ...form, clearKey: e.target.checked, key: "" })}
                  />
                  {tr("清除已保存密钥")}
                </label>
              )}
          </div>
        )}
        <div className="search-settings-actions">
          <button
            type="button"
            className="secondary"
            disabled={busy || changed || !!current}
            onClick={() => void submit("save")}
          >
            {tr("保存")}
          </button>
          {connection && (
            <button
              type="button"
              className="secondary"
              disabled={busy || !current}
              onClick={() => void submit("verify")}
            >
              {tr("验证搜索")}
            </button>
          )}
          {connection && (
            <button
              type="button"
              className="text-button"
              disabled={busy || !current}
              onClick={() => void submit("remove")}
            >
              {tr("移除服务")}
            </button>
          )}
          {changed && (
            <button
              type="button"
              className="text-button"
              disabled={busy}
              onClick={() => {
                setDraft(null);
                setFeedback(null);
              }}
            >
              {tr("载入当前设置")}
            </button>
          )}
        </div>
        {(busy || notice) && <p role="status">{busy ? tr("正在处理…") : notice}</p>}
      </div>
    </section>
  );
}
