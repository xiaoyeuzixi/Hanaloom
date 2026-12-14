import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";

const privatePluginPaths =
  /(?:^|\/)(?:plugins\/|[\w-]+\.extension\.json$|PLUGIN_DEVELOPMENT\.md$)|\/extensions\/review\.rs$/i;
const privatePluginCode =
  /\b(?:\w+_delivery_plugin|ReviewPluginAction)\b|\bfn\s+task_review_plugin\b|[\w-]+\.extension\.json|安装插件|启用验收插件|MCP 与插件/;
const sourceFile = /\.(?:c?js|css|json|md|mjs|rs|toml|tsx?)$/i;

export function isPrivatePluginPath(path) {
  return privatePluginPaths.test(path);
}

export function checkReleaseContent(path, content) {
  if (isPrivatePluginPath(path) || (sourceFile.test(path) && privatePluginCode.test(content))) {
    throw new Error(`发布材料含第三方插件内容：${path}`);
  }
}

export function checkInstallerSources(root) {
  // 普通和签名安装包走同一规则，连同会原样复制进前端产物的 public 一起检查。
  for (const directory of [
    "app/src",
    "app/public",
    "app/src-tauri/src",
    "crates/hanaloom-core/src",
    "crates/hanaloom-integrations/src",
  ]) {
    for (const item of readdirSync(join(root, directory), {
      recursive: true,
      withFileTypes: true,
    })) {
      if (!item.isFile()) continue;
      const file = join(item.parentPath, item.name);
      const path = relative(root, file).replaceAll("\\", "/");
      checkReleaseContent(path, sourceFile.test(path) ? readFileSync(file, "utf8") : "");
    }
  }
}
