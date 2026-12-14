import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import { restoreImageDrafts } from "./features/chat/ChatImages";
import "./styles.css";

// 业务行自行处理右键和菜单键，其余区域不显示 WebView 的浏览器操作。
document.addEventListener("contextmenu", (event) => event.preventDefault(), true);

// 首帧用上次显示的主题，Rust 快照到达后仍以用户的实际设置为准。
try {
  if (localStorage.getItem("hanabi.last-theme") === "dark") {
    document.documentElement.dataset.theme = "dark";
  }
} catch {
  // WebView 禁用本地缓存时继续启动。
}
const root = document.getElementById("root");
if (!root) throw new Error("应用挂载点不存在。");
const renderer = ReactDOM.createRoot(root);
if (isTauri() && getCurrentWindow().label === "guide") {
  void import("./features/window/UsageGuide").then(({ UsageGuide }) =>
    renderer.render(<UsageGuide />),
  );
} else {
  void restoreImageDrafts();
  renderer.render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}
