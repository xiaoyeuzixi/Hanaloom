import english from "./en.json" with { type: "json" };
import type { Language } from "./generated/contracts";

export type Locale = Exclude<Language, "system">;
export type Message = keyof typeof english;
let locale: Locale = "zh-CN";
const listeners = new Set<() => void>();

export function systemLocale(language: string): Locale {
  return /^zh(?:$|[-_])/i.test(language) ? "zh-CN" : "en";
}

export function currentLocale() {
  return locale;
}

export function setLocale(next: Locale) {
  if (locale === next) return;
  locale = next;
  for (const listener of listeners) listener();
}

export function subscribeLocale(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

// 只处理应用文案。用户输入、工具返回值和文件内容作为参数原样插入，不参与二次替换。
export function tr(message: Message, ...args: unknown[]): string {
  const text = locale === "en" ? english[message] : message;
  return args.length ? text.replace(/\{(\d+)\}/g, (_, i) => String(args[i])) : text;
}

// 保留相同的格式化入口，切换语言时再按需创建对应实例。
export function numberFormat(options?: Intl.NumberFormatOptions) {
  const cache: Partial<Record<Locale, Intl.NumberFormat>> = {};
  return {
    format(value: number | bigint) {
      const key = locale;
      cache[key] ??= new Intl.NumberFormat(key, options);
      return cache[key].format(value);
    },
  };
}

export function dateFormat(options: Intl.DateTimeFormatOptions) {
  const cache: Partial<Record<Locale, Intl.DateTimeFormat>> = {};
  return {
    format(value: number | Date) {
      const key = locale;
      cache[key] ??= new Intl.DateTimeFormat(key, options);
      return cache[key].format(value);
    },
  };
}
