import { invoke } from "@tauri-apps/api/core";
import { ChevronDown, Copy } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { ExternalMcpAccess } from "../../generated/contracts";
import { errorMessage } from "../../state/useApplication";

const modes: Record<ExternalMcpAccess, string> = {
  off: "关闭",
  readOnly: "仅查看",
  collaborate: "允许协作",
};

export function ExternalMcp() {
  const [access, setAccess] = useState<ExternalMcpAccess>();
  const [config, setConfig] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const lock = useRef(false);
  useEffect(() => {
    let current = true;
    void invoke<ExternalMcpAccess>("external_mcp_settings")
      .then((value) => {
        if (current) setAccess(value);
      })
      .catch((error) => {
        if (current) setNotice(errorMessage(error));
      });
    return () => {
      current = false;
    };
  }, []);

  async function act(operation: () => Promise<void>) {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    setNotice("");
    try {
      await operation();
    } catch (error) {
      setNotice(errorMessage(error));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  return (
    <section className="external-mcp-settings" aria-label="外部客户端访问">
      <header>
        <div>
          <h3>外部客户端访问</h3>
          <p>允许当前 Windows 用户的本机应用通过 MCP 访问 {__APP_NAME__}。</p>
        </div>
        <select
          aria-label="外部 MCP 权限"
          value={access ?? "off"}
          disabled={busy || access === undefined}
          onChange={(event) => {
            const next = event.target.value as ExternalMcpAccess;
            void act(async () => {
              await invoke("set_external_mcp_access", { access: next });
              setAccess(next);
              setConfig("");
            });
          }}
        >
          {Object.entries(modes).map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </header>
      {access && access !== "off" && (
        <>
          <p className="field-hint">
            {access === "readOnly"
              ? "可查看会话、协作记录和网页来源。"
              : "可发送消息、管理会话、配置模型和扩展。"}
            新连接可在应用退出后从后台启动。
          </p>
          <button
            type="button"
            className="secondary"
            disabled={busy}
            aria-expanded={!!config}
            onClick={() => {
              if (config) {
                setConfig("");
              } else
                void act(async () => {
                  const value = await invoke("external_mcp_config");
                  setConfig(JSON.stringify(value, null, 2));
                });
            }}
          >
            连接配置 <ChevronDown size={14} aria-hidden="true" />
          </button>
          {config && (
            <div className="external-mcp-config">
              <textarea
                readOnly
                spellCheck={false}
                aria-label="外部 MCP 连接配置"
                value={config}
                onFocus={(event) => event.target.select()}
              />
              <div>
                <button
                  type="button"
                  className="secondary"
                  disabled={busy}
                  onClick={() =>
                    void act(async () => {
                      await navigator.clipboard.writeText(config);
                      setNotice("已复制连接配置");
                    })
                  }
                >
                  <Copy size={14} aria-hidden="true" />
                  复制配置
                </button>
              </div>
            </div>
          )}
        </>
      )}
      {notice && <p role="status">{notice}</p>}
    </section>
  );
}
