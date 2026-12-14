import { useState } from "react";
import type { FileLocation } from "./WorkspaceFiles";

export type Section = "文件" | "变更";
export type DocumentTab = FileLocation & {
  id: string;
  root: string;
  section: Section;
};
type State = {
  tabs: DocumentTab[];
  selected: Partial<Record<Section, string>>;
  pinned: DocumentTab[];
};
const empty: State = { tabs: [], selected: {}, pinned: [] };
export type CloseMode = "one" | "others" | "right" | "all";

/** 一次更新整排标签。右击后台标签时保留原焦点，只有当前页被关闭才选相邻页。 */
export function closeTabs(s: State, id: string, mode: CloseMode): State {
  const current = s.tabs.find((t) => t.id === id);
  if (!current) return s;
  const { section, root } = current;
  const group = s.tabs.filter((t) => t.section === section && t.root === root);
  const at = group.indexOf(current);
  const remove = new Set(
    group.filter(
      (t, i) =>
        mode === "all" ||
        (mode === "right" ? i > at : mode === "others" ? t !== current : t === current),
    ),
  );
  const selected = group.find((t) => t.id === s.selected[section]);
  const next =
    mode === "all" ? undefined : mode === "one" ? (group[at + 1] ?? group[at - 1]) : current;
  return {
    ...s,
    tabs: s.tabs.filter((t) => !remove.has(t)),
    selected:
      selected && remove.has(selected) ? { ...s.selected, [section]: next?.id } : s.selected,
  };
}

export function useDocumentTabs(project: string) {
  const [scope, setScope] = useState(project);
  const [state, set] = useState<State>(empty);
  if (scope !== project) {
    setScope(project);
    set(empty);
  }
  function open(section: Section, root: string, file: FileLocation) {
    const id = JSON.stringify([
      section,
      root,
      file.path,
      !!file.directory,
      file.group,
      file.turn?.runId,
    ]);
    set((s) => ({
      ...s,
      tabs: s.tabs.some((t) => t.id === id) ? s.tabs : [...s.tabs, { ...file, section, root, id }],
      selected: { ...s.selected, [section]: id },
    }));
  }
  function select(section: Section, id?: string) {
    set((s) => ({ ...s, selected: { ...s.selected, [section]: id } }));
  }
  function close(id: string, mode: CloseMode = "one") {
    set((s) => closeTabs(s, id, mode));
  }
  function pin(doc: DocumentTab) {
    set((s) => ({
      ...s,
      pinned: s.pinned.some((t) => t.id === doc.id)
        ? s.pinned.filter((t) => t.id !== doc.id)
        : [...s.pinned, doc],
    }));
  }
  return { ...state, open, select, close, pin };
}
