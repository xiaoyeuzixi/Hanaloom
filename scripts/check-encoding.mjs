import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { extname } from "node:path";

// 只检查受版本管理约束的文本；本地凭据与运行数据不会被读取。
const paths = execFileSync("git", ["ls-files", "-co", "--exclude-standard", "-z"], {
  encoding: "utf8",
})
  .split("\0")
  .filter(Boolean);
const binary = new Set([".png", ".jpg", ".jpeg", ".ico", ".woff2"]);
const decoder = new TextDecoder("utf-8", { fatal: true });
const failures = [];
for (const path of new Set(paths)) {
  if (binary.has(extname(path))) continue;
  // 已跟踪但在工作区被删除的文件（尚未提交的删除）没有内容可检查。
  if (!existsSync(path)) continue;
  const bytes = readFileSync(path);
  if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    failures.push(`${path}: 不允许 UTF-8 BOM`);
  }
  let content;
  try {
    content = decoder.decode(bytes);
  } catch {
    failures.push(`${path}: 不是有效 UTF-8`);
    continue;
  }
  if (content.includes("\0")) failures.push(`${path}: 文本含 NUL 字符`);
  const batch = /\.(cmd|bat)$/i.test(path);
  if (batch ? /(?<!\r)\n|\r(?!\n)/.test(content) : content.includes("\r")) {
    failures.push(`${path}: 换行应为 ${batch ? "CRLF" : "LF"}`);
  }
  if (content && !content.endsWith("\n")) failures.push(`${path}: 缺少结尾换行`);
}
if (failures.length) {
  console.error(failures.join("\n"));
  process.exitCode = 1;
} else {
  console.log(`编码检查通过：${new Set(paths).size} 个文件，UTF-8 无 BOM。`);
}
