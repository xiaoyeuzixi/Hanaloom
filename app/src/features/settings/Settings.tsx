import {
  Blocks,
  Bot,
  CircleUserRound,
  Layers,
  Monitor,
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
  Language,
  SearchConnection,
  SettingsTab,
  Snapshot,
  Theme,
  WindowCloseBehavior,
} from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { useIntegrations } from "../../state/integrations";
import { Accounts } from "./Accounts";
import { AppUpdateSection } from "./AppUpdateSection";
import { ExtensionSettings } from "./ExtensionSettings";
import { ExternalMcp } from "./ExternalMcp";
import { Models } from "./Models";
import { RunCacheSection } from "./RunCacheSection";
import { Runtimes } from "./Runtimes";
import type { AppUpdateControl } from "./useAppUpdate";
import { VoicePackSection } from "./VoicePackSection";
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
  language,
  onLanguage,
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
  language: Language;
  onLanguage: (language: Language) => void;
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
      title={tr("设置")}
      status={working || error || feedback}
      onClose={onClose}
      className="settings-dialog"
    >
      <nav className="settings-tabs" aria-label={tr("设置分类")}>
        {categories.map(([id, label, Icon]) => (
          <button
            key={id}
            type="button"
            aria-pressed={tab === id}
            disabled={busy}
            onClick={() => onTab(id)}
          >
            <Icon size={16} strokeWidth={1.75} aria-hidden="true" />
            {tr(label)}
          </button>
        ))}
      </nav>
      {(tab === "mcp" || tab === "skill") && (
        <div className="settings-content">
          {!__MACOS__ && tab === "mcp" && <ExternalMcp />}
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
            {tr("最大并发 Agent 数")}
            <small className="field-hint" aria-live="polite">
              {limitInput === null ? tr("1–400 · 默认 100") : tr("当前 {0} · 1–400", runLimit)}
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
            {tr("应用")}
          </button>
        </form>
        <Runtimes active={tab === "runtimes"} />
      </div>
      {tab === "controls" && (
        <div className="settings-content">
          <section className="settings-section" aria-labelledby="browser-control-settings">
            <h3 id="browser-control-settings">{tr("浏览器与操控")}</h3>
            {(
              [
                [
                  "hanaloomTools",
                  tr("Hanaloom 扩展工具"),
                  tr(
                    "提供团队、技能、MCP、联网和桌面工具及内置使用说明。Agent 自主选择调用。关闭后沿用 Agent 原生工具。",
                  ),
                ],
                [
                  "builtinBrowser",
                  tr("内置浏览器"),
                  tr("在会话侧栏中打开网页。关闭后会同时关闭所有内置标签页。"),
                ],
                [
                  "browserControl",
                  tr("Agent 联网"),
                  tr("允许所有会话搜索、阅读和操作网页。完全权限下的终端仍可联网。"),
                ],
                ["desktopControl", tr("桌面操控"), tr("让 Agent 操作会话中选定的 Windows 窗口。")],
              ] as const
            )
              .filter(([key]) => !__MACOS__ || key === "hanaloomTools")
              .map(([key, label, detail]) => (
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
          <h3>{tr("外观")}</h3>
          <fieldset className="theme-choices" aria-label={tr("主题")}>
            <button
              type="button"
              disabled={busy}
              aria-pressed={theme === "system"}
              onClick={() => onTheme("system")}
            >
              <Monitor size={20} />
              {tr("跟随系统")}
            </button>
            <button
              type="button"
              disabled={busy}
              aria-pressed={theme === "light"}
              onClick={() => onTheme("light")}
            >
              <Sun size={20} />
              {tr("浅色")}
            </button>
            <button
              type="button"
              disabled={busy}
              aria-pressed={theme === "dark"}
              onClick={() => onTheme("dark")}
            >
              <Moon size={20} />
              {tr("深色")}
            </button>
          </fieldset>
          <label className="appearance-choice">
            <span>{tr("语言")}</span>
            <select
              value={language}
              disabled={busy}
              onChange={(event) => onLanguage(event.currentTarget.value as Language)}
            >
              <option value="system">{tr("跟随系统")}</option>
              <option value="zh-CN" lang="zh-CN">
                简体中文
              </option>
              <option value="en" lang="en">
                English
              </option>
            </select>
          </label>
          <label className="control-preference">
            <span>
              <strong>{tr("减少动态效果")}</strong>
              <small>{tr("关闭时跟随系统设置。")}</small>
            </span>
            <input
              type="checkbox"
              role="switch"
              aria-label={tr("减少动态效果")}
              aria-checked={reducedMotion}
              checked={reducedMotion}
              disabled={busy}
              onChange={(e) => onReducedMotion(e.target.checked)}
            />
          </label>
        </section>
        {!__MACOS__ && tab === "appearance" && (
          <AppUpdateSection
            update={update}
            unsaved={unsaved || (limitInput !== null && Number(limitInput) !== runLimit)}
          />
        )}
        {!__MACOS__ && tab === "appearance" && <VoicePackSection />}
        <section className="settings-section">
          <h3>{tr("关闭窗口")}</h3>
          <label className="appearance-choice">
            <span>{tr("关闭时")}</span>
            <select
              value={closeBehavior}
              disabled={busy}
              onChange={(event) =>
                onCloseBehavior(event.currentTarget.value as WindowCloseBehavior)
              }
            >
              <option value="ask">{tr("询问关闭方式")}</option>
              <option value="exit">{tr("退出应用")}</option>
              {!__MACOS__ && <option value="background">{tr("在后台运行")}</option>}
            </select>
          </label>
        </section>
        {tab === "appearance" && <RunCacheSection />}
      </div>
    </Modal>
  );
}
