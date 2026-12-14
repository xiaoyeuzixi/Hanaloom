// 只为所属项目中的文件生成操作入口。最终访问仍由 Rust 校验真实路径和链接。
export function localLinkPath(href: string, project: string, base = "") {
  if (!project || !href || href.startsWith("#")) return;
  let path: string;
  try {
    path = decodeURIComponent(href.split(/[?#]/, 1)[0] ?? "").replaceAll("\\", "/");
  } catch {
    return;
  }
  path = path
    .replace(/^file:\/\/\/(?=[a-z]:\/)/i, "")
    .replace(/^\/(?=[a-z]:\/)/i, "")
    .replace(/:\d+(?::\d+)?$/, "");
  const folder = `${project
    .replaceAll("\\", "/")
    .replace(/^\/\/\?\//, "")
    .replace(/\/+$/, "")}/`;
  if (!path || path.startsWith("//") || path.includes("\0")) return;
  const windows = /^[A-Za-z]:\//.test(folder);
  const within = windows
    ? path.toLowerCase().startsWith(folder.toLowerCase())
    : path.startsWith(folder);
  if (within) path = path.slice(folder.length);
  else if (path.startsWith("/") || path.includes(":")) return;
  else if (base) path = `${base}/${path}`;
  const parts: string[] = [];
  for (const segment of path.split("/")) {
    if (segment === "" || segment === ".") continue;
    if (segment === "..") {
      if (!parts.pop()) return;
    } else {
      if (segment.includes(":")) return;
      parts.push(segment);
    }
  }
  return parts.length ? parts.join("/") : undefined;
}
