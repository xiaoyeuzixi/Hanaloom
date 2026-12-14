import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useRef, useState } from "react";
import type { ExtensionEntry, LocalSkill } from "../../generated/contracts";
import { tr } from "../../i18n.ts";
import { errorMessage } from "../../state/useApplication";
import { SkillList } from "./SkillList";

const hiddenPreference = "hanaloom.hidden-local-skills";

// 以来源和目录名记住隐藏状态，技能更新后仍隐藏，不把本机绝对路径存入偏好。
function localKey(skill: LocalSkill) {
  return `${skill.source}/${skill.path.split(/[/\\]/).at(-1)}`;
}

function readHidden() {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(hiddenPreference) ?? "[]");
    if (Array.isArray(saved))
      return new Set<string>(saved.filter((key) => typeof key === "string"));
  } catch {
    // 无法读取偏好时仍允许查看和安装本机技能。
  }
  return new Set<string>();
}

export function LocalSkills({
  installed,
  busy,
  install,
}: {
  installed: ExtensionEntry[];
  busy: boolean;
  install: (path: string) => Promise<void>;
}) {
  const [skills, setSkills] = useState<LocalSkill[]>([]);
  const [reading, setReading] = useState(true);
  const [error, setError] = useState("");
  const [hidden, setHidden] = useState(readHidden);
  const [showHidden, setShowHidden] = useState(false);
  const generation = useRef(0);
  const refresh = useCallback(() => {
    const request = ++generation.current;
    setReading(true);
    setError("");
    void invoke<LocalSkill[]>("skill_discover")
      .then((rows) => {
        if (generation.current === request) setSkills(rows);
      })
      .catch((e) => {
        if (generation.current === request) setError(errorMessage(e));
      })
      .finally(() => {
        if (generation.current === request) setReading(false);
      });
  }, []);
  useEffect(() => {
    refresh();
    return () => {
      generation.current++;
    };
  }, [refresh]);
  const installedIds = new Set(installed.map((s) => s.id));
  const available = skills.filter((s) => !installedIds.has(s.id));
  const concealed = available.filter((s) => hidden.has(localKey(s)));
  const restoring = showHidden && concealed.length > 0;
  const rows = restoring ? concealed : available.filter((s) => !hidden.has(localKey(s)));
  function changeVisibility(targets: LocalSkill[]) {
    const next = new Set(hidden);
    for (const skill of targets) {
      if (restoring) next.delete(localKey(skill));
      else next.add(localKey(skill));
    }
    try {
      if (next.size) localStorage.setItem(hiddenPreference, JSON.stringify([...next]));
      else localStorage.removeItem(hiddenPreference);
      setHidden(next);
      setShowHidden(restoring && targets.length < rows.length);
      setError("");
    } catch {
      setError(tr("无法保存隐藏状态，请检查本机存储后重试。"));
    }
  }
  return (
    <section className="local-skills" aria-label={tr("本机已有技能")}>
      <SkillList
        key={String(restoring)}
        title={restoring ? tr("已隐藏") : tr("本机已有技能")}
        items={rows}
        busy={busy || reading}
        action={restoring ? tr("批量恢复") : tr("批量隐藏")}
        apply={changeVisibility}
        controls={
          <>
            {concealed.length > 0 && (
              <button
                type="button"
                className="text-button"
                onClick={() => setShowHidden(!restoring)}
              >
                {restoring ? tr("返回列表") : tr("已隐藏 ({0})", concealed.length)}
              </button>
            )}
            <button type="button" className="text-button" disabled={reading} onClick={refresh}>
              {reading ? tr("正在读取…") : tr("刷新")}
            </button>
          </>
        }
      >
        {(skill, rowId) => (
          <>
            <div className="extension-info">
              <strong>
                <label htmlFor={rowId}>{skill.name}</label>
              </strong>
              <small id={`${rowId}-detail`}>{skill.issue ?? skill.source}</small>
            </div>
            <div className="extension-item-actions">
              <button
                type="button"
                className="text-button"
                disabled={busy || reading}
                onClick={() => changeVisibility([skill])}
              >
                {restoring ? tr("恢复") : tr("隐藏")}
              </button>
              {!restoring && !skill.issue && (
                <button
                  type="button"
                  className="secondary"
                  disabled={busy || reading}
                  onClick={() => install(skill.path)}
                >
                  {tr("在 {0} 中使用", __APP_NAME__)}
                </button>
              )}
            </div>
          </>
        )}
      </SkillList>
      {error && <p role="alert">{error}</p>}
      {!rows.length && !reading && !error && (
        <p className="field-hint">
          {concealed.length
            ? tr("本机技能已全部隐藏，可在「已隐藏」中恢复。")
            : skills.length
              ? tr("本机发现的技能均已添加。")
              : tr("未在本机技能目录中找到技能。可用「安装技能」选择其他位置。")}
        </p>
      )}
    </section>
  );
}

export function PackageSource({
  busy,
  install,
  cancel,
}: {
  busy: boolean;
  install: (path: string, source?: "local" | "github") => Promise<void>;
  cancel: () => void;
}) {
  const [path, setPath] = useState("");
  const [source, setSource] = useState<"local" | "github">("local");
  const [url, setUrl] = useState("");
  const [error, setError] = useState("");
  async function choose(directory: boolean) {
    setError("");
    try {
      const result = await open({
        multiple: false,
        directory,
        title: directory ? tr("选择文件夹") : tr("选择技能文件或压缩包"),
        filters: directory
          ? undefined
          : [
              {
                name: tr("技能文件"),
                extensions: ["md", "zip", "skill"],
              },
            ],
      });
      if (typeof result === "string") {
        setPath(result);
        await install(result);
      }
    } catch (e) {
      setError(errorMessage(e));
    }
  }
  return (
    <form
      className="extension-form"
      onSubmit={(e) => {
        e.preventDefault();
        setError("");
        if (source === "github") {
          void install(url.trim(), source);
        } else {
          void install(path.trim().replace(/^"(.*)"$/, "$1"));
        }
      }}
    >
      <fieldset className="theme-choices" aria-label={tr("技能来源")}>
        {(["local", "github"] as const).map((item) => (
          <button
            type="button"
            key={item}
            aria-pressed={source === item}
            disabled={busy}
            onClick={() => {
              setSource(item);
              setError("");
            }}
          >
            {item === "local" ? tr("本机") : "GitHub"}
          </button>
        ))}
      </fieldset>
      {source === "github" ? (
        <label>
          {tr("SKILL.md 永久链接")}
          <input
            type="url"
            required
            maxLength={2048}
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder={tr("https://github.com/作者/仓库/blob/提交号/…/SKILL.md")}
            aria-describedby="github-skill-hint"
            spellCheck={false}
            autoComplete="off"
            disabled={busy}
          />
          <small id="github-skill-hint">
            {tr("在 GitHub 的 SKILL.md 文件页按 Y，再复制地址。")}
          </small>
        </label>
      ) : (
        <>
          <div className="package-sources">
            <button
              type="button"
              className="secondary"
              disabled={busy}
              onClick={() => choose(true)}
            >
              {tr("选择文件夹")}
            </button>
            <button
              type="button"
              className="secondary"
              disabled={busy}
              onClick={() => choose(false)}
            >
              {tr("选择文件或压缩包")}
            </button>
          </div>
          <label>
            {tr("本地路径")}
            <input
              required
              value={path}
              onChange={(e) => setPath(e.target.value)}
              placeholder={tr("也可粘贴文件夹、SKILL.md、.zip 或 .skill 路径")}
            />
          </label>
        </>
      )}
      {error && <p role="alert">{error}</p>}
      <div className="modal-actions">
        <button type="button" className="secondary" onClick={cancel} disabled={busy}>
          {tr("取消")}
        </button>
        <button
          type="submit"
          className="primary"
          disabled={busy || !(source === "github" ? url : path).trim()}
        >
          {source === "github" ? tr("安装技能") : tr("从路径安装")}
        </button>
      </div>
    </form>
  );
}
