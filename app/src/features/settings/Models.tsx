import { invoke } from "@tauri-apps/api/core";
import { ArrowLeft, ChevronRight, Plus, Trash2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Modal } from "../../components/Modal";
import type { Provider, ProviderReferenceGroup } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { errorMessage } from "../../state/useApplication";
import { AgentAssignments } from "./AgentAssignments";
import { ModelCatalog } from "./ModelCatalog";
import { ProviderForm, protocolNames } from "./ProviderForm";
import { balanceText, ServiceBalance, useServiceBalances } from "./ServiceBalance";
import "./models.css";

export function Models({ visible }: { visible: boolean }) {
  const {
    providers: allProviders,
    working,
    toolModels,
    runtimeName,
    configure,
    setFeedback,
  } = useIntegrations();
  const providers = allProviders.filter(
    (p) => p.source === "manual" && p.credential.kind !== "native",
  );
  const [selected, setSelected] = useState("");
  const balances = useServiceBalances(providers, visible);
  const [form, setForm] = useState<Provider | "new" | null>(null);
  const [query, setQuery] = useState("");
  const [removing, setRemoving] = useState("");
  const focus = useRef<HTMLElement>(null);
  const active = providers.find((p) => p.id === selected);
  const target = visible && providers.find((p) => p.id === removing);
  const page = form ? `form:${typeof form === "string" ? form : form.id}` : (active?.id ?? "list");
  // 页面切换回到标题；查询与选择草稿仍留在本组件，不复制持久状态。
  useEffect(() => {
    if (page) {
      focus.current?.closest(".settings-content")?.scrollTo({ top: 0 });
      focus.current?.focus({ preventScroll: true });
      setFeedback("");
    }
  }, [page, setFeedback]);
  const assignedTo = (provider: Provider) =>
    toolModels.filter((b) => b.providerIds.includes(provider.id)).map((b) => b.runtimeId);
  const usage = (provider: Provider) => {
    const assigned = assignedTo(provider);
    if (assigned.length) return assigned.map(runtimeName).join(tr("、"));
    return tr("尚未选择 Agent");
  };
  const removeButton = (provider: Provider) => (
    <button
      type="button"
      className="text-button provider-remove"
      aria-label={active ? undefined : tr("移除服务 {0}", provider.name)}
      disabled={!!working}
      onClick={() => {
        setFeedback("");
        setRemoving(provider.id);
      }}
    >
      {active ? tr("移除此服务") : tr("移除")}
    </button>
  );

  return (
    <section className="models-page" ref={focus} tabIndex={-1} aria-label={tr("模型服务管理")}>
      {form ? (
        <ProviderForm
          key={form === "new" ? "new" : form.id}
          provider={form === "new" ? undefined : form}
          onDone={(id) => {
            setForm(null);
            if (id) setSelected(id);
          }}
        />
      ) : active ? (
        <div key={active.id}>
          <button
            type="button"
            className="text-button service-back"
            onClick={() => setSelected("")}
          >
            <ArrowLeft size={15} aria-hidden="true" />
            {tr("模型服务")}
          </button>
          <div className="section-heading service-heading">
            <div>
              <h3>{active.name}</h3>
              <p>{protocolNames[active.protocol]}</p>
            </div>
            <button
              type="button"
              className="secondary"
              disabled={!!working}
              onClick={() => setForm(active)}
            >
              {tr("编辑服务")}
            </button>
          </div>
          <AgentAssignments
            value={assignedTo(active)}
            disabled={!!working}
            onChange={(runtimeIds) =>
              void configure({ type: "assignProviderTools", providerId: active.id, runtimeIds })
            }
          />
          <ServiceBalance
            reading={balances.values[active.id]}
            onRefresh={() => void balances.refresh(active.id, true)}
          />
          <ModelCatalog key={active.id} provider={active} />
          <div className="service-remove">{removeButton(active)}</div>
        </div>
      ) : (
        <div key="provider-list">
          <div className="section-heading">
            <div>
              <h3>
                {tr("模型服务")} <span className="service-count">{providers.length}</span>
              </h3>
              <p>{tr("你添加的接口，可分配给多个 Agent。")}</p>
            </div>
            <button
              type="button"
              className="primary"
              disabled={!!working}
              onClick={() => setForm("new")}
            >
              <Plus size={16} aria-hidden="true" />
              {tr("添加服务")}
            </button>
          </div>
          {providers.length > 0 && (
            <input
              aria-label={tr("搜索模型服务")}
              placeholder={tr("搜索服务或 Agent")}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          )}
          <div className="provider-list">
            {providers
              .filter((provider) =>
                `${provider.name} ${usage(provider)}`
                  .toLowerCase()
                  .includes(query.trim().toLowerCase()),
              )
              .map((provider) => (
                <div className="provider-row" key={provider.id}>
                  <button
                    className="provider-item"
                    type="button"
                    onClick={() => setSelected(provider.id)}
                  >
                    <span className="provider-copy">
                      <strong>{provider.name}</strong>
                      <span>
                        {provider.models.length} {tr("个模型 ·")} {usage(provider)}
                      </span>
                    </span>
                    <span className="provider-count service-balance-value">
                      {balanceText(balances.values[provider.id], true)}
                    </span>
                    <ChevronRight size={16} aria-hidden="true" />
                  </button>
                  {removeButton(provider)}
                </div>
              ))}
          </div>
          {providers.length === 0 && (
            <p className="service-empty">{tr("添加模型服务时，选择使用它的 Agent。")}</p>
          )}
          {providers.length > 0 &&
            !providers.some((p) =>
              `${p.name} ${usage(p)}`.toLowerCase().includes(query.trim().toLowerCase()),
            ) && <p className="service-empty">{tr("没有匹配的服务，试试其他名称。")}</p>}
          <p className="service-origin-note">
            {tr("工具已有模型只供原工具使用，可在“Agent 工具”中查看。")}
          </p>
        </div>
      )}
      {target && (
        <ProviderRemoval
          key={target.id}
          provider={target}
          close={() => setRemoving("")}
          onRemoved={() => {
            setRemoving("");
            setSelected("");
            setFeedback(tr("已移除「{0}」。", target.name));
          }}
        />
      )}
    </section>
  );
}

const referenceLabels: Record<ProviderReferenceGroup["kind"], string> = {
  get session() {
    return tr("会话");
  },
};

function ProviderRemoval({
  provider,
  onRemoved,
  close,
}: {
  provider: Provider;
  onRemoved: () => void;
  close: () => void;
}) {
  const { id: providerId, name } = provider;
  const { write, working, feedback } = useIntegrations();
  const [groups, setGroups] = useState<ProviderReferenceGroup[]>();
  const [error, setError] = useState("");
  const sequence = useRef(0);
  const refresh = useCallback(async () => {
    const request = ++sequence.current;
    setGroups(undefined);
    setError("");
    try {
      const result = await invoke<ProviderReferenceGroup[]>("provider_references", { providerId });
      if (request === sequence.current) setGroups(result);
    } catch (cause) {
      if (request === sequence.current) setError(errorMessage(cause));
    }
  }, [providerId]);
  useEffect(() => {
    void refresh();
    return () => {
      sequence.current += 1;
    };
  }, [refresh]);
  const total = groups?.reduce((sum, group) => sum + group.total, 0) ?? 0;
  return (
    <Modal
      title={tr("移除模型服务")}
      icon={Trash2}
      tone="danger"
      onClose={() => !working && close()}
    >
      <div className="dialog-body service-references">
        <strong>{tr("「{0}」", name)}</strong>
        {total > 0 ? (
          <>
            <p role="status">
              {tr("将移除此服务及其模型，影响")} {total}{" "}
              {tr("项配置。聊天记录保留，续聊时可更换模型。")}
            </p>
            <details>
              <summary>{tr("查看受影响的配置")}</summary>
              <ul>
                {groups?.map(({ kind, total, names }) => (
                  <li key={kind}>
                    <strong>
                      {referenceLabels[kind]} {total} {tr("项")}
                    </strong>
                    <span>
                      {names.map((label) => tr("「{0}」", label || tr("未命名"))).join(tr("、"))}
                      {total > names.length && tr("，另有 {0} 项", total - names.length)}
                    </span>
                  </li>
                ))}
              </ul>
            </details>
          </>
        ) : groups ? (
          <p>{tr("将从本机移除此服务的连接、模型配置和 Agent 分配。重新使用时需要再次添加。")}</p>
        ) : !error ? (
          <p role="status">{tr("正在核对服务引用…")}</p>
        ) : null}
        {(error || feedback) && <p role="alert">{error || feedback}</p>}
      </div>
      <footer className="modal-actions">
        <button type="button" className="secondary" disabled={!!working} onClick={close}>
          {tr("取消")}
        </button>
        {error ? (
          <button type="button" className="secondary" onClick={() => void refresh()}>
            {tr("重新检查")}
          </button>
        ) : (
          <button
            type="button"
            className="primary destructive"
            disabled={!groups || !!working}
            onClick={() =>
              void write("remove_provider", { providerId }, tr("正在移除…")).then((next) => {
                if (next) onRemoved();
                else return refresh();
              })
            }
          >
            {working || tr("确认移除")}
          </button>
        )}
      </footer>
    </Modal>
  );
}
