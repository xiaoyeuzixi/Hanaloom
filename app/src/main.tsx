import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import { restoreAppearance } from "./appearance";
import { restoreImageDrafts } from "./features/chat/ChatImages";
import { tr } from "./i18n.ts";
import { migratePreferences } from "./state/localDraft";
import "./styles.css";

// 业务行自行处理右键和菜单键，其余区域不显示 WebView 的浏览器操作。
document.addEventListener("contextmenu", (event) => event.preventDefault(), true);

let preferencesReady = false;
try {
  migratePreferences(localStorage);
  preferencesReady = true;
} catch {
  // 存储不可用或已满时保留旧图片，不能把尚未迁移的附件当成孤立文件清理。
}
restoreAppearance();
const root = document.getElementById("root");
if (!root) throw new Error(tr("应用挂载点不存在。"));
const renderer = ReactDOM.createRoot(root);
if (isTauri() && getCurrentWindow().label === "guide") {
  void import("./features/window/UsageGuide").then(({ UsageGuide }) =>
    renderer.render(<UsageGuide />),
  );
} else {
  if (preferencesReady) void restoreImageDrafts();
  renderer.render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}
