<p align="center">
  <img src="app/icon.png" width="84" height="84" alt="Lyra">
</p>

<h1 align="center">Lyra</h1>

<p align="center"><strong>把常用的 AI Agent、模型和本地项目放进同一个 Windows 工作区。</strong></p>
<p align="center">
  <a href="https://github.com/xiaoyeuzixi/Lyra/releases/tag/v0.1.0-BETA.1"><strong>下载 Windows x64 · BETA</strong></a>
  &nbsp; · &nbsp; <a href="INSTALL.md">安装与构建</a>
  &nbsp; · &nbsp; <a href="app/src/features/window/usage-guide.md">使用指南</a>
  &nbsp; · &nbsp; <a href="CONTRIBUTING.md">参与开发</a>
</p>

Lyra 是一款基于 Rust、Tauri 和 TypeScript 的开源桌面应用。你可以选一个 Agent 持续打磨同一份作品，也可以让多个 Agent 使用各自的模型和工具，在同一个项目里讨论、分工、实现和复核。

比如，你准备给现有应用加一套导出功能。可以先让团队比较格式、兼容性和失败恢复方式，等成员认可同一份方案后，点一次「确认方案并制作」。开发时能查看成员之间的消息、工具执行记录和 Git 差异，结束后能看到交付结果、耗时和模型用量。

![Lyra 的新建任务窗口，可选择任务模式、项目和成员](docs/images/task.png)

## 第一次使用

1. 前往 [Releases](https://github.com/xiaoyeuzixi/Lyra/releases)，下载 `Lyra_0.1.0-BETA.1_x64-setup.exe`。当前是测试版，建议先用一个可还原的项目体验。
2. 在「设置 → Agent 工具」检测本机已有的工具，或按提示安装需要的 CLI。支持本机登录的工具可以沿用自己的账号。
3. 想接入其他模型时，在「模型服务」填写服务地址和凭据，获取或填写模型，选中一个或多个兼容的 Agent，点击「添加并分配」。
4. 新建会话，选择工具、模型和权限。需要读写文件时关联项目，需要协作时打开「新建任务」或在会话里让 Agent 创建团队。

Lyra 不附带模型额度或共享密钥。使用在线模型时，费用、限额、可用模型和数据处理规则由你选择的服务决定。

## 怎样选择任务

| 模式 | 适合什么时候用 | 日常与编程示例 |
| --- | --- | --- |
| **单 Agent** | 目标集中，需要一个人持续完善细节 | 润色文章、打磨一个动画、定位一个疑难错误 |
| **头脑风暴** | 还缺方向，希望看到互不影响的想法。成员看不到彼此的消息和答案 | 活动主题、命名、新功能和交互创意 |
| **讨论方案** | 目标已经明确，需要比较取舍。全员认可同一版后直接给出方案，全程只读 | 旅行安排、技术选型、故障复盘 |
| **讨论后制作** | 希望先定方案。全员认可后等你确认，也可以继续补充要求 | 活动策划、接口改版、数据库迁移 |
| **团队创作** | 已有明确需求，几项工作可以同时推进并相互复核 | 研究报告、前后端联调、跨模块开发和测试 |
| **Agent 集群** | 大量相对独立的工作可以拆开检查和汇总 | 批量文档分析、跨组件兼容性检查、大型仓库审查 |

普通团队任务最多选择 9 位工作成员。10 位及以上工作成员使用集群，集群名单最多容纳 400 人，包含主持人。**名单容量与实际并发数不同**，实际并发还受本机配置、CLI 和服务配额影响。

支持主持人的模式可以额外指定一位 Agent 协调和汇总。成员仍能直接沟通，具体分工由你和 Agent 决定。头脑风暴保持独立构思。任务完成后，主会话直接呈现结果，点击「查看详情」可追溯过程。

## 主要功能

### 在同一个项目里使用不同工具

- **Agent 接入**。包含 Codex、Claude Code、DeepSeek Harness、Gemini CLI、Kimi Code、Qwen Code、OpenCode、Kilo、Pi、Cline、CodeBuddy、ZCode 和 GitHub Copilot CLI 的适配代码。各工具支持的登录、协议、模型和权限有所不同，按设置页检测结果选择。
- **自定义模型服务**。支持 OpenAI 兼容的 Chat Completions 和 Responses，以及 Anthropic、Gemini 等协议。随版本提供的模型目录收录 2026 年发布的模型。常见日期后缀可复用同系列参考参数，实际请求保留服务商提供的完整型号。
- **独立配置**。为团队和成员设置默认提示词、技能、权限与模型。每次会话可以临时追加或替换提示词，开始前可检查生效内容。
- **会话管理**。关联本地项目，搜索历史、归档会话或导出 Markdown。可查看单次和累计耗时、输入输出 Token、缓存命中与服务报告的额度。

![添加模型服务时选择要使用它的 Agent](docs/images/models.png)

### 从讨论跟到交付

- 可以手动建队、批量添加成员，也可以让会话里的 Agent 创建项目和团队。保存名单不会自动开始任务。
- 「协作现场」和「协作回放」展示消息从谁发给谁。可以缩放视图、选择成员、查看运行过程和工具调用，按需停止单个成员或所有运行。
- 工作区提供文件预览、Git 变更对照和网页预览。撤销改动前可以查看差异。已有文件发生冲突时需要先核对内容。
- 方案有异议时可以继续讨论。补充新要求后，成员需要重新核对相同版本。遇到长时间无进展的讨论，会保留已有记录并提示卡在哪里。

### 需要时再开启扩展能力

| 能力 | 如何使用 |
| --- | --- |
| 技能与 MCP | 导入、启用技能，连接 MCP 服务。在会话中选择本次需要的能力。 |
| 外部客户端 | 在「设置 → MCP」选择关闭、仅查看或允许协作，复制本机连接配置。外部客户端与桌面窗口共用项目、会话和设置。 |
| 联网搜索 | 按需配置 Mwmbl、SearXNG 或 DeepSeek Search。可用性取决于所选服务与网络。 |
| 浏览器 | 基于 [Playwright](https://github.com/microsoft/playwright) 提供网页操作和项目预览，可选择交给 Agent 操作的页面。 |
| 桌面操控 | 按需准备 [Windows-MCP](https://github.com/CursorTouch/Windows-MCP) 组件。开启后选择具体窗口，用完可以断开。 |

## 数据、权限与更新

项目文件和会话记录保存在本机。由 Lyra 管理的模型服务密钥使用 Windows 凭据管理器保存。调用在线服务时，任务文本、选中的文件、页面或窗口内容可能交给相应的模型或工具处理。请只授权你信任的服务和窗口。

建议从「只读」开始，需要编辑时再切换到「工作区修改」。完全权限下，终端可能访问项目目录外的文件并直接联网。执行重要变更前先提交或备份项目。

官方安装版通过 GitHub Releases 检查更新。BETA 与正式版使用同一套版本顺序，后续发布更高版本即可在「设置 → 外观与更新」升级。下载完成后应用会校验签名，安装和重启需要你确认。**首个 BETA 安装包暂未取得 Windows 发布者证书**，首次运行可能出现未知发布者提示。请核对下载来源与 [SHA-256](INSTALL.md)。

## 技术实现

| 位置 | 主要职责 |
| --- | --- |
| [`app/src`](app/src) | React 19、TypeScript、Vite。会话、任务、协作视图、设置和浅色／深色主题 |
| [`app/src-tauri`](app/src-tauri) | Tauri 2、Rust、WebView2。窗口、系统集成、MCP 接入、安装与更新 |
| [`crates/hanabi-core`](crates/hanabi-core) | Rust 和 SQLite。维护项目、会话、任务、权限、方案版本和用量等状态 |
| [`crates/hanabi-integrations`](crates/hanabi-integrations) | CLI 适配、模型服务、技能、搜索、桌面工具和外部服务通信 |
| [`catalog`](catalog) | 模型能力参考与来源信息 |

桌面界面和外部 MCP 通过同一套 Rust 业务逻辑操作数据。前端契约由 Rust 类型生成。工具选择、模型判断与成员分工保留在用户和 Agent 手中。

### 本地开发

准备 Windows x64、Git、Node.js 24、Rust 1.98 或更高版本的 MSVC 工具链、Visual Studio C++ 桌面开发工具和 WebView2。

```powershell
git clone https://github.com/xiaoyeuzixi/Lyra.git
Set-Location Lyra
npm ci
npm run dev
```

构建可安装版本、校验下载和排查启动问题见 [安装文档](INSTALL.md)。本次支持范围与已知限制见 [BETA 说明](docs/RELEASE_STATUS.md)。

## 一起完善 Lyra

欢迎通过 [Issues](https://github.com/xiaoyeuzixi/Lyra/issues) 报告问题、讨论想法，或从自己的 Fork 发起 [Pull Request](https://github.com/xiaoyeuzixi/Lyra/pulls)。请附复现步骤和验证结果。界面改动可以提供脱敏的前后截图。维护者会结合自动检查与代码审查决定是否合并。

阅读 [贡献指南](CONTRIBUTING.md) · [安全报告](SECURITY.md) · [MIT 许可证](LICENSE) · [第三方声明](docs/THIRD_PARTY.md)

**QQ 交流群：1093399154**
