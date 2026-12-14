import { invoke, isTauri } from "@tauri-apps/api/core";
import { useLayoutEffect, useSyncExternalStore } from "react";
import type { Language, Theme } from "./generated/contracts";
import { currentLocale, type Locale, setLocale, subscribeLocale, systemLocale } from "./i18n.ts";

export function useLocale() {
  return useSyncExternalStore(subscribeLocale, currentLocale);
}

function remember(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // 缓存仅供下一次首帧使用，持久设置由 Rust 快照管理。
  }
}

function showLanguage(locale: Locale) {
  document.documentElement.lang = locale;
  setLocale(locale);
}

export function restoreAppearance() {
  let language = systemLocale(navigator.language);
  try {
    if (localStorage.getItem("hanaloom.last-theme") === "dark") {
      document.documentElement.dataset.theme = "dark";
    }
    const last = localStorage.getItem("hanaloom.last-language");
    if (last === "zh-CN" || last === "en") language = last;
  } catch {
    // 禁用本地缓存时仍能正常启动。
  }
  showLanguage(language);
}

export function useAppearance(theme?: Theme, language?: Language) {
  const locale = useLocale();
  useLayoutEffect(() => {
    if (!theme) return;
    const dark = window.matchMedia("(prefers-color-scheme: dark)");
    const sync = () => {
      const resolved = theme === "system" ? (dark.matches ? "dark" : "light") : theme;
      document.documentElement.dataset.theme = resolved;
      remember("hanaloom.last-theme", resolved);
    };
    sync();
    if (theme !== "system") return;
    dark.addEventListener("change", sync);
    return () => dark.removeEventListener("change", sync);
  }, [theme]);
  useLayoutEffect(() => {
    if (!language) return;
    let request = 0;
    const sync = async () => {
      const id = ++request;
      const next =
        language !== "system"
          ? language
          : isTauri()
            ? await invoke<Locale>("system_language").catch(() => systemLocale(navigator.language))
            : systemLocale(navigator.language);
      // 切换到指定语言后，之前的系统语言查询不能再覆盖它。
      if (id !== request) return;
      showLanguage(next);
      remember("hanaloom.last-language", next);
    };
    void sync();
    if (language !== "system") return;
    window.addEventListener("languagechange", sync);
    window.addEventListener("focus", sync);
    return () => {
      request++;
      window.removeEventListener("languagechange", sync);
      window.removeEventListener("focus", sync);
    };
  }, [language]);
  return locale;
}
