# 第三方软件和素材

Hanaloom 自有代码使用 [MIT 许可证](../LICENSE)。第三方组件仍按各自许可提供。产品名称和标志用于识别对应的工具，不代表关联方为 Hanaloom 提供担保。

## 随应用提供

[Windows 依赖与许可全文](../app/public/licenses/THIRD-PARTY-NOTICES.txt) 按包名、版本、源代码地址和许可文本编号索引。清单涵盖 Windows x64 的 Rust 常规依赖、前端生产依赖及 NSIS，包含可能在链接或打包时被剔除的组件。未改动的 MPL-2.0 组件可从索引所列版本的源码地址获取。依赖版本见 [Cargo.lock](../Cargo.lock) 和 [package-lock.json](../package-lock.json)。

| 内容 | 来源 | 声明 |
| --- | --- | --- |
| Agent 标志 | [Lobe Icons](https://github.com/lobehub/lobe-icons) 1.107.0 | [MIT](../app/public/licenses/agent-icons/Lobe-Icons.txt) |
| DeepSeek Harness 标志，调整填色 | [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness/tree/da0d9842537f4ce472691d53ad9467eaa5a0b0a8) | [MIT](../app/public/licenses/agent-icons/DeepSeek-Harness.txt) |
| Kimi Code 标志 | [Kimi Code](https://github.com/MoonshotAI/kimi-code/tree/c2dcfe7280189f02561ee1f488958d3681ec792c) | [MIT](../app/public/licenses/agent-icons/Kimi-Code.txt) |
| ZCode 标志 | [ZCode](https://github.com/zai-org/ZCode/tree/a4b4445141eb7d3b3e99eada9292775383bfc44e) | [Apache-2.0](../app/public/licenses/agent-icons/ZCode.txt) |
| 模型能力参考 | [Models.dev](https://github.com/anomalyco/models.dev) 及目录中标注的各厂商资料 | [Models.dev MIT](../app/public/licenses/model-catalog/models-dev-MIT.txt) |
| 内置操作技能部分方法与指引的中文适配 | [Superpowers](https://github.com/obra/superpowers/tree/22f0b463e7a5e579904dd6211a520321035526f7) | [MIT](../app/public/licenses/hanaloom-skill/Superpowers-MIT.txt) |

## 按需安装或使用

- 离线语音输入从 [sherpa-onnx 2.0.4](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.4)（[Apache-2.0](https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.4/LICENSE)）下载 Windows x64 CPU 运行库，包含 [ONNX Runtime](https://github.com/microsoft/onnxruntime/blob/main/LICENSE)（MIT）。[X-ASR](https://github.com/Gilgamesh-J/X-ASR)（Apache-2.0）的中英文模型来自[官方模型发布页](https://github.com/k2-fsa/sherpa-onnx/releases/tag/asr-models)，使用 2026-06-05 的 480 ms 流式标点 INT8 版本。两个压缩包由用户在设置中选择下载，安装程序不携带这些文件。

- 浏览器使用 [Playwright Core](https://github.com/microsoft/playwright) 及配套浏览器组件。Windows 界面使用 [Microsoft Edge WebView2](https://developer.microsoft.com/microsoft-edge/webview2/)。
- 桌面操控按需下载 [Windows-MCP](https://github.com/CursorTouch/Windows-MCP) 的控件模块、[CPython](https://www.python.org/) 和 [comtypes](https://github.com/enthought/comtypes)，保留下载包中的许可证及控件组件的 [Apache-2.0 声明](../app/public/licenses/windows-desktop/Apache-2.0.txt)。
- 联网搜索支持开源项目 [Mwmbl](https://github.com/mwmbl/mwmbl)、[SearXNG](https://github.com/searxng/searxng)，也可接入 [DeepSeek Search API](https://api-docs.deepseek.com/guides/search/)。
- 用户选择的 Agent CLI、技能、MCP 服务、模型供应商和联网搜索服务各自适用其使用条款和许可。接入前请检查来源、访问权限与费用。
