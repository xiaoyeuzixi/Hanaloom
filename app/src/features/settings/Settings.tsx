import {
  Blocks,
  Bot,
  CircleUserRound,
  Layers,
  Moon,
  Paintbrush,
  PanelsTopLeft,
  Sparkles,
  Sun,
} from "lucide-react";
import { useState } from "react";
import { Modal } from "../../components/Modal";
import type {
  DesktopTools,
  SearchConnection,
  SettingsTab,
  Snapshot,
  Theme,
  WindowCloseBehavior,
} from "../../generated/contracts";
import { useIntegrations } from "../../state/integrations";
import { Accounts } from "./Accounts";
import { AppUpdateSection } from "./AppUpdateSection";
import { ExtensionSettings } from "./ExtensionSettings";
import { ExternalMcp } from "./ExternalMcp";
import { Models } from "./Models";
import { RunCacheSection } from "./RunCacheSection";
import { Runtimes } from "./Runtimes";
import type { AppUpdateControl } from "./useAppUpdate";
import { WebSearch } from "./WebSearch";

const categories = [
  ["models", "模型服务", Layers],
  ["accounts", "账号与额度", CircleUserRound],
  ["runtimes", "Agent 工具", Bot],
  ["mcp", "MCP", Blocks],
  ["skill", "技能", Sparkles],
  ["controls", "内置工具", PanelsTopLeft],
  ["appearance", "外观与更新", Paintbrush],
] as const;

export function Settings({
  tab,
  onTab,
  search,
  revision,
  accept,
  theme,
  reducedMotion,
  runLimit,
  onRunLimit,
  onReducedMotion,
  closeBehavior,
  onCloseBehavior,
  desktopTools,
  onDesktopTools,
  busy,
  error,
  onTheme,
  onClose,
  update,
  unsaved,
}: {
  tab: SettingsTab;
  onTab: (tab: SettingsTab) => void;
  search: SearchConnection | null;
  revision: number;
  accept: (state: Snapshot) => void;
  theme: Theme;
  reducedMotion: boolean;
  runLimit: number;
  onRunLimit: (limit: number) => Promise<boolean>;
  onReducedMotion: (enabled: boolean) => void;
  closeBehavior: WindowCloseBehavior;
  onCloseBehavior: (behavior: WindowCloseBehavior) => void;
  desktopTools: DesktopTools;
  onDesktopTools: (settings: DesktopTools) => void;
  busy: boolean;
  error: string;
  onTheme: (theme: Theme) => void;
  onClose: () => void;
  update: AppUpdateControl;
  unsaved: boolean;
}) {
  const [limitInput, setLimitInput] = useState<string | null>(null);
  const { working, feedback } = useIntegrations();
  return (
    <Modal
      title="设置"
      status={working || error || feedback}
      onClose={onClose}
      className="settings-dialog"
    >
      <nav className="settings-tabs" aria-label="设置分类">
        {categories.map(([id, label, Icon]) => (
          <button
            key={id}
            type="button"
            aria-pressed={tab === id}
            disabled={busy}
            onClick={() => onTab(id)}
          >
            <Icon size={16} strokeWidth={1.75} aria-hidden="true" />
            {label}
          </button>
        ))}
      </nav>
      {(tab === "mcp" || tab === "skill") && (
        <div className="settings-content">
          {tab === "mcp" && <ExternalMcp />}
          <ExtensionSettings key={tab} kind={tab} revision={revision} accept={accept} />
        </div>
      )}
      <div className="settings-content" hidden={tab !== "models"}>
        <Models visible={tab === "models"} />
      </div>
      {tab === "accounts" && (
        <div className="settings-content">
          <Accounts />
        </div>
      )}
      <div className="settings-content" hidden={tab !== "runtimes"}>
        <form
          className="concurrency-setting"
          onSubmit={async (event) => {
            event.preventDefault();
            const limit = Number(new FormData(event.currentTarget).get("limit"));
            if (limit === runLimit || (await onRunLimit(limit))) {
              setLimitInput((current) => (current === limitInput ? null : current));
            }
          }}
        >
          <label htmlFor="agent-run-limit">
            最大并发 Agent 数
            <small className="field-hint" aria-live="polite">
              {limitInput === null ? "1–400 · 默认 100" : `当前 ${runLimit} · 1–400`}
            </small>
          </label>
          <input
            id="agent-run-limit"
            name="limit"
            type="number"
            min={1}
            max={400}
            step={1}
            required
            value={limitInput ?? runLimit}
            onChange={(event) => setLimitInput(event.currentTarget.value)}
          />
          <button type="submit" className="secondary" disabled={busy}>
            应用
          </button>
        </form>
        <Runtimes active={tab === "runtimes"} />
      </div>
      {tab === "controls" && (
        <div className="settings-content">
          <section className="settings-section" aria-labelledby="browser-control-settings">
            <h3 id="browser-control-settings">浏览器与操控</h3>
            {(
              [
                [
                  "lyraTools",
                  "Lyra 扩展工具",
                  "提供团队、技能、MCP、联网和桌面工具及内置使用说明。Agent 自主选择调用。关闭后沿用 Agent 原生工具。",
                ],
                [
                  "builtinBrowser",
                  "内置浏览器",
                  "在会话侧栏中打开网页。关闭后会同时关闭所有内置标签页。",
                ],
                [
                  "browserControl",
                  "Agent 联网",
                  "允许所有会话搜索、阅读和操作网页。完全权限下的终端仍可联网。",
                ],
                ["desktopControl", "桌面操控", "让 Agent 操作会话中选定的 Windows 窗口。"],
              ] as const
            ).map(([key, label, detail]) => (
              <label className="control-preference" key={key}>
                <span>
                  <strong>{label}</strong>
                  <small>{detail}</small>
                </span>
                <input
                  type="checkbox"
                  role="switch"
                  aria-label={label}
                  aria-checked={desktopTools[key]}
                  checked={desktopTools[key]}
                  disabled={busy}
                  onChange={(event) =>
                    onDesktopTools({ ...desktopTools, [key]: event.target.checked })
                  }
                />
              </label>
            ))}
          </section>
          <WebSearch connection={search} revision={revision} accept={accept} />
        </div>
      )}
      <div className="settings-content" hidden={tab !== "appearance"}>
        <section className="settings-section">
          <h3>外观</h3>
          <div className="theme-choices">
            <button
              type="button"
              disabled={busy}
              aria-pressed={theme === "light"}
              onClick={() => onTheme("light")}
            >
              <Sun size={20} />
              浅色
            </button>
            <button
              type="button"
              disabled={busy}
              aria-pressed={theme === "dark"}
              onClick={() => onTheme("dark")}
            >
              <Moon size={20} />
              深色
            </button>
          </div>
          <label className="control-preference">
            <span>
              <strong>减少动态效果</strong>
              <small>关闭时跟随系统设置。</small>
            </span>
            <input
              type="checkbox"
              role="switch"
              aria-label="减少动态效果"
              aria-checked={reducedMotion}
              checked={reducedMotion}
              disabled={busy}
              onChange={(e) => onReducedMotion(e.target.checked)}
            />
          </label>
        </section>
        <section className="settings-section">
          <h3>关闭窗口</h3>
          <label className="window-close-setting">
            <span>关闭时</span>
            <select
              aria-label="关闭时"
              value={closeBehavior}
              disabled={busy}
              onChange={(event) =>
                onCloseBehavior(event.currentTarget.value as WindowCloseBehavior)
              }
            >
              <option value="ask">询问关闭方式</option>
              <option value="exit">退出应用</option>
              <option value="background">在后台运行</option>
            </select>
          </label>
        </section>
        {tab === "appearance" && (
          <AppUpdateSection
            update={update}
            unsaved={unsaved || (limitInput !== null && Number(limitInput) !== runLimit)}
          />
        )}
        {tab === "appearance" && <RunCacheSection />}
      </div>
    </Modal>
  );
}
