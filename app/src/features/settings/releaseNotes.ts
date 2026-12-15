import type { Locale } from "../../i18n.ts";

// 仅按发布者标明的语言分段。未分段的说明原样展示，避免误删含英文产品名的中文段落。
export function releaseNotes(notes: string | null | undefined, locale: Locale) {
  const text = notes?.trim() ?? "";
  const sections = text.split(/^## (简体中文|English)[ \t]*\r?$/m);
  if (sections.length !== 5 || sections[0] || sections[1] === sections[3]) return text;
  const preferred = locale === "en" ? "English" : "简体中文";
  const first = sections[2]?.trim();
  const second = sections[4]?.trim();
  return (sections[1] === preferred ? first : second) || first || second || "";
}
