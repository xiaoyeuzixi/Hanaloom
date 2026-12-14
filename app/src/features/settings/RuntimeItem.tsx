import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useState } from "react";
import { AgentIcon } from "../../components/AgentIcon";
import type { RuntimeEntry } from "../../generated/contracts";
import { useIntegrations } from "../../state/integrations";
import { ToolNativeModels } from "./ToolNativeModels";

export function RuntimeItem({ runtime }: { runtime: RuntimeEntry }) {
  const {
    runtimeName,
    disabledRuntimes,
    providers: allProviders,
    toolModels,
    toolUpdates,
    configure,
    operations,
    working,
    run,
    write,
  } = useIntegrations();
  const [confirming, setConfirming] = useState(false);
  const disabled = disabledRuntimes.includes(runtime.id);
  const operation = [...operations].reverse().find((o) => o.runtimeId === runtime.id);
  const busy = operation && !operation.finished;
  const update = toolUpdates.find(
    (u) => u.runtimeId === runtime.id && u.installedVersion === runtime.installedVersion,
  );
  const available = runtime.runnable && update?.status === "available";
  const incompatible = runtime.installed && !runtime.runnable;
  const providers = allProviders.filter(
    (p) => p.source === "manual" && p.credential.kind !== "native",
  );
  const assigned = (toolModels.find((b) => b.runtimeId === runtime.id)?.providerIds ?? []).filter(
    (id) => providers.some((p) => p.id === id),
  );
  const versionLabel = incompatible
    ? update?.status === "incompatible"
      ? update.message
      : "此安装的运行入口或版本尚未确认兼容。"
    : update?.message || "尚未检查更新";
  return (
    <article className="runtime-item" aria-label={runtimeName(runtime.id)}>
      <div className="runtime-heading">
        <div>
          <h4 className="agent-title">
            <AgentIcon runtime={runtime.id} size={22} />
            {runtimeName(runtime.id)}
          </h4>
          <p>
            {runtime.installed
              ? `${runtime.installedVersion ?? "版本未知"} · ${runtime.usingSystem ? "系统安装" : "应用管理"}`
              : "未安装"}
            {disabled ? " · 已停用" : ""}
          </p>
          {runtime.installed && (
            <p
              className="runtime-version"
              role="status"
              data-version={disabled ? undefined : update?.status}
            >
              {versionLabel}
            </p>
          )}
        </div>
        <div className="runtime-actions">
          {!busy && (available || incompatible) && runtime.installable && (
            <button
              className="secondary"
              type="button"
              disabled={!!working}
              onClick={() =>
                void write(
                  "install_tool",
                  { runtimeId: runtime.id },
                  incompatible ? "正在安装兼容版本…" : "正在开始更新…",
                )
              }
            >
              {incompatible ? "安装兼容版本" : "更新"}
            </button>
          )}
          {!busy && !runtime.installed && runtime.installable && (
            <button
              className="secondary"
              type="button"
              disabled={!!working}
              onClick={() => void write("install_tool", { runtimeId: runtime.id }, "正在开始安装…")}
            >
              安装
            </button>
          )}
          {!runtime.installed && !runtime.installable && <span className="field-hint">待适配</span>}
          <button
            className="text-button"
            type="button"
            disabled={!!working || !!busy}
            onClick={() =>
              void configure({ type: "setToolEnabled", runtimeId: runtime.id, enabled: disabled })
            }
          >
            {disabled ? "启用" : "停用"}
          </button>
        </div>
      </div>
      {operation && (busy || ["failed", "interrupted", "cancelled"].includes(operation.phase)) && (
        <div className="runtime-progress" role="status">
          <span>{operation.message}</span>
          {busy && operation.phase !== "uninstalling" && (
            <button
              className="text-button"
              type="button"
              onClick={() =>
                void run("正在取消…", () =>
                  invoke("cancel_tool_install", {
                    runtimeId: runtime.id,
                    operationId: operation.id,
                  }),
                )
              }
            >
              取消
            </button>
          )}
        </div>
      )}
      <details className="runtime-details">
        <summary>模型与配置</summary>
        <ToolNativeModels runtimeId={runtime.id} />
        <details>
          <summary>分配我的模型服务</summary>
          <p className="field-hint">只列出你添加的服务。工具原有模型只供它自己使用。</p>
          {providers.map((provider) => (
            <label className="assignment-option" key={provider.id}>
              <input
                type="checkbox"
                checked={assigned.includes(provider.id)}
                disabled={!!working}
                onChange={(e) =>
                  void configure({
                    type: "assignToolModels",
                    assignment: {
                      runtimeId: runtime.id,
                      providerIds: e.target.checked
                        ? [...assigned, provider.id]
                        : assigned.filter((id) => id !== provider.id),
                    },
                  })
                }
              />
              {provider.name}
            </label>
          ))}
          {!providers.length && <p className="field-hint">先在模型服务中添加接口。</p>}
        </details>
      </details>
      <details
        className="runtime-details"
        onToggle={(e) => {
          if (!e.currentTarget.open) setConfirming(false);
        }}
      >
        <summary>管理</summary>
        <p className="field-hint">{runtime.note}</p>
        {update && (
          <p className="field-hint">
            最近检查：{new Date(update.checkedAt * 1000).toLocaleString("zh-CN")}
          </p>
        )}
        <p className="field-hint">停用后不会再用于新会话和成员，已有配置与历史保留。</p>
        {runtime.usingSystem && (
          <p className="field-hint">
            {runtime.runnable
              ? "会话直接使用此系统安装。卸载请使用原安装方式。"
              : "此系统安装由原安装器管理。"}
          </p>
        )}
        {runtime.runnable && runtime.usingSystem && !runtime.managed && runtime.installable && (
          <button
            className="text-button"
            type="button"
            disabled={!!working || !!busy}
            onClick={() => void write("install_tool", { runtimeId: runtime.id }, "正在开始安装…")}
          >
            安装供 {__APP_NAME__} 使用的版本
          </button>
        )}
        {runtime.managed && (
          <div className="runtime-uninstall">
            {confirming ? (
              <>
                <p>
                  卸载 {runtimeName(runtime.id)}{" "}
                  的应用内版本并停用？模型配置、会话和系统安装的版本会保留。
                </p>
                <div className="inline-form">
                  <button
                    className="secondary"
                    type="button"
                    disabled={!!working || !!busy}
                    onClick={() =>
                      void write("uninstall_tool", { runtimeId: runtime.id }, "正在开始卸载…").then(
                        (next) => {
                          if (next) setConfirming(false);
                        },
                      )
                    }
                  >
                    确认卸载
                  </button>
                  <button
                    className="text-button"
                    type="button"
                    onClick={() => setConfirming(false)}
                  >
                    取消
                  </button>
                </div>
              </>
            ) : (
              <button
                className="text-button"
                type="button"
                disabled={!!working || !!busy}
                onClick={() => setConfirming(true)}
              >
                卸载应用内版本
              </button>
            )}
          </div>
        )}
        {runtime.sourceUrl && (
          <button
            className="text-button"
            type="button"
            disabled={!!working}
            onClick={() => void run("正在打开来源…", () => openUrl(runtime.sourceUrl))}
          >
            官方来源与说明
          </button>
        )}
      </details>
    </article>
  );
}
