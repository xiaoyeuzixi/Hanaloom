import { ChevronRight, File, Folder } from "lucide-react";
import { type ReactNode, useContext, useState } from "react";
import { fileMenuEvents, WorkspaceLinks } from "./fileMenu";

export type ChangeLeaf = {
  path: string;
  root: string;
  source?: string;
  suffix: ReactNode;
  open: () => void;
};

export function ChangeTree({ rows, prefix = "" }: { rows: ChangeLeaf[]; prefix?: string }) {
  const [collapsed, setCollapsed] = useState<string[]>([]);
  const links = useContext(WorkspaceLinks);
  const folders = new Map<string, ChangeLeaf[]>();
  const files: ChangeLeaf[] = [];
  for (const row of rows) {
    const rest = row.path.slice(prefix.length);
    const slash = rest.indexOf("/");
    if (slash < 0) {
      files.push(row);
      continue;
    }
    const name = rest.slice(0, slash);
    const group = folders.get(name);
    if (group) group.push(row);
    else folders.set(name, [row]);
  }
  return (
    <div className="workspace-tree change-tree">
      {Array.from(folders, ([name, paths]) => {
        const closed = collapsed.includes(name);
        return (
          <div key={name}>
            <button
              className="workspace-row"
              type="button"
              aria-expanded={!closed}
              {...(links &&
              paths[0] &&
              paths.every((p) => p.root === paths[0]?.root && (!p.source || p.path === p.source))
                ? fileMenuEvents(`${prefix}${name}`, links.menu, paths[0].root)
                : {})}
              onClick={() =>
                setCollapsed((old) => (closed ? old.filter((f) => f !== name) : [...old, name]))
              }
            >
              <ChevronRight className={closed ? "" : "chevron-open"} size={12} />
              <Folder size={14} />
              <span>{name}</span>
            </button>
            {!closed && <ChangeTree rows={paths} prefix={`${prefix}${name}/`} />}
          </div>
        );
      })}
      {files.map((f) => (
        <button
          key={f.path}
          type="button"
          className="workspace-row change-leaf"
          title={f.path}
          {...(links ? fileMenuEvents(f.source ?? f.path, links.menu, f.root) : {})}
          onClick={f.open}
        >
          <File size={14} />
          <span>{f.path.slice(prefix.length)}</span>
          {f.suffix}
        </button>
      ))}
    </div>
  );
}
