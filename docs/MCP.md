# 把 Hanaloom 接入你的工作流

在 Codex、Claude Code 等客户端里使用 Hanaloom 时，外部 Agent 可以调用 Hanaloom 的工具。比如，外部 Agent 负责跟你沟通需求，Hanaloom 的团队负责讨论和实现，外部 Agent 再读取最终交付和 Git 变更，继续跟你核对。你可以随时打开 Hanaloom 查看同一个任务，也可以只在原客户端里查看进度。

## 选择接入方式

| 入口 | 适合的用法 | 怎么接 |
| --- | --- | --- |
| [Codex](https://developers.openai.com/codex/mcp/) | 在已有代码会话里调用 Hanaloom 团队，跟踪文件变化 | 在运行 Hanaloom 的 Windows 电脑上添加本地 `stdio` 服务 |
| [Claude Code](https://code.claude.com/docs/en/mcp) | 保留当前项目上下文，把独立任务交给 Hanaloom | 在该项目目录注册本地 `stdio` 服务 |
| 其他本机 MCP 客户端 | 查会话、发消息、取结果、组合已有工具 | 支持 `mcpServers` 的客户端可合并 Hanaloom 生成的配置，也可以单独填写命令和参数 |
| [ChatGPT 网页版的自定义应用](https://help.openai.com/en/articles/12584461) | 从支持该能力的工作区调用远程工具 | ChatGPT 使用远程 MCP，可按官方文档了解 Secure MCP Tunnel。Hanaloom 当前只提供本机 `stdio`，没有随安装包提供远程端点，不能直接粘贴 Windows 程序路径 |

## 在 Windows 上连接

1. 安装并打开 Hanaloom，在「设置 → MCP → 外部客户端访问」选择「仅查看」。
2. 点「连接配置 → 复制配置」。配置中的 `command` 指向当前安装的程序，`args` 为 `["--mcp"]`。连接名为 `hanaloom`，工具名统一以 `hanaloom_` 开头。
3. 在希望使用 Hanaloom 的项目目录打开 PowerShell，读取刚复制的配置。

```powershell
$hanaloom = (Get-Clipboard -Raw | ConvertFrom-Json).mcpServers.hanaloom
if (-not $hanaloom.command -or -not (Test-Path -LiteralPath $hanaloom.command -PathType Leaf)) {
    throw '请重新复制 Hanaloom 的连接配置，并核对程序路径。'
}
$hanaloom.command
```

确认显示的路径来自你安装的 Hanaloom。按实际使用的客户端选择下面一条命令。

**Codex**

```powershell
codex mcp add hanaloom -- $hanaloom.command --mcp
```

**Claude Code**

```powershell
claude mcp add --transport stdio --scope local hanaloom -- $hanaloom.command --mcp
```

重新打开客户端的对话，或按客户端说明重新连接 MCP 服务。先发一条不会启动模型任务的请求。

> 调用 Hanaloom 的 `hanaloom_state`，传入 `{"view":"summary"}`。告诉我当前权限和选中的项目，再查询有哪些任务正在进行。先不要改动任何内容。

如果客户端能读到 `access`、`revision` 和项目状态，就已经连上了。没有选中项目时，项目标识可以为空。需要发起工作时，将 Hanaloom 的外部访问切换为「允许协作」，再刷新客户端的工具列表。Hanaloom 的模型服务和外部客户端的模型分别配置，连接 MCP 不会自动把一方的密钥交给另一方。

## 一个任务从创建到交付

外部 Agent 有两种组队方式。你可以把任务交给 Hanaloom 的单 Agent，让它在会话内自行组队，也可以让外部 Agent 按指定配置直接建立团队和任务。

**把组队决定交给单 Agent**

> 用 Hanaloom 新建一个不关联项目的单 Agent 会话，沿用我指定的可用模型，允许工作区修改。把下面的需求发给它。请自主组队，在独立项目中做一个离线家庭物品清单，支持筛选、导出和误删恢复。请启动团队并告诉我项目目录和任务名。

外部 Agent 用 `hanaloom_mutate` 的 `saveSession` 保存单人会话，未关联项目时 `projectId` 为空字符串。再用 `hanaloom_send_message` 发送需求。会话里的 Agent 可以调用 `team_save`、`task_create`、`task_start`。外部客户端可通过 `hanaloom_state` 的 `tasks` 视图查找新任务，再按任务会话跟进。单人会话和团队任务各有自己的会话 ID。

**由外部 Agent 按配置直接建队**

> 在 Hanaloom 里找到当前目录对应的项目。建一个「导出功能」团队，3 位成员分别负责界面、接口和只读测试，另设 1 位主持人。使用我已分配给这些工具的模型。建立「讨论后制作」任务，比较 CSV 和 JSON 的兼容性、隐私和失败恢复。先把名单、模型、权限和目标给我看，暂不启动。

想混用不同模型时，可以再补充一句。

> 先查 Hanaloom 已配置的模型和可用工具。界面成员使用我指定的视觉模型，接口成员使用代码模型，测试成员使用推理模型。把每个人的实际型号、服务商和分工列出来给我核对。如果有模型尚未分配给对应工具，请指出缺哪项配置。

核对名单后，可以继续说“现在启动刚才保存的任务”。以下操作都可以在原对话中提出。

| 阶段 | 可以交给外部 Agent 的工作 | 对应的 Hanaloom 工具 |
| --- | --- | --- |
| 找项目 | 找到当前工作目录对应的项目和可用模型。需要时关联已有目录或新建独立项目 | `hanaloom_state`、`hanaloom_mutate` |
| 建立任务 | 保存团队或任务，核对项目和成员，再启动这个任务 | `hanaloom_mutate` 的 `saveTeam`、`saveTask`，以及 `hanaloom_start_task` |
| 跟进工作 | 查看谁在处理哪些内容、工具执行情况和成员之间的消息，按需补充要求 | `hanaloom_conversation`、`hanaloom_agent_flow`、`hanaloom_run`、`hanaloom_send_message` |
| 确认方案 | 「讨论后制作」全员认可同一版方案时，打开对应窗口由你确认。需要调整时继续在原会话提出修改 | `hanaloom_show_window`、`hanaloom_send_message` |
| 取回成果 | 只读取本次方案和最终答复，按需核对文件、Git 差异、用量和实际耗时 | `hanaloom_conversation` 的 `results`、`hanaloom_workspace`、`hanaloom_usage_overview` |
| 中止或重试 | 停止指定成员或整组，按原会话里的运行记录重试 | `hanaloom_stop_conversation`、`hanaloom_send_message` |

**在原会话插话或继续修改**

桌面聊天框在团队工作时默认排队。按 Enter 或点发送后，正文留在待发区，全组正常完成后依次发送。点某一条的「立即插入」可提前投递。Ctrl+Enter 插入当前输入，输入框为空时插入第一条。团队停止、暂停或出错时，剩余消息保留，等待手动处理。

外部客户端调用 `hanaloom_send_message` 时带上 `sessionId`、当前根运行的 `feedbackRunId`、`expectedRevision`、唯一的 `requestId` 和文字 `text`。指定 `queueAction` 为 `enqueue` 可排队。省略 `queueAction` 并指定 `feedbackRunId` 会立即插入。运行中只接受文字。重发同一条消息时复用原请求号。

`hanaloom_conversation` 的最新一页通过 `queued` 返回当前协作授权下的外部待发消息。对已有消息沿用 `requestId`，将它当前的 `root` 作为 `feedbackRunId`，省略 `text`。`queueAction` 可选 `insert` 立即插入、`remove` 移除，或在空闲时用 `send` 单独发送。桌面用户的未发内容不向 MCP 公开。交付后，在原会话省略 `feedbackRunId` 和 `queueAction`，用新的 `requestId` 直接说明要改哪里。

有主持人时，只有主持人收到这些原话，由它决定请谁参与。没有主持人时，原成员分别收到，按各自职责判断。头脑风暴成员之间仍看不到对方的消息。`hanaloom_conversation` 的会话记录在 `supplements` 中按根运行返回用户补充，`hostOnly` 表示仅主持人收件。发送回执表示应用已收下消息。

**重试整个会话**

外部客户端发起的任务全部停下后，调用 `hanaloom_send_message`，传入原 `sessionId`、最新的 `expectedRevision` 和新的 `requestId`，将 `retryOf` 设为当前会话最新的根运行 ID。省略正文、图片和插话参数。尚未完成工作的主持人和成员会在原项目中继续，沿用各自的模型和可见上下文。已交付的成果保留，草稿和待发消息不会随重试发送。请求超时后重发同一次操作要沿用原 `requestId`，避免重复启动。

客户端需要主动查询进度或读取结果。外部对话中没有提供给 Hanaloom 的内容，不会自动成为团队上下文。启动成员后，模型服务可能按各自的计费规则产生费用。

## 外部客户端还可以做什么

下面按用途列出其他 MCP 工具。只有当前权限允许的操作才会出现在工具定义中。

| 用途 | 工具 | 示例 |
| --- | --- | --- |
| 找回记录 | `hanaloom_conversation_search`、`hanaloom_conversation_export`、`hanaloom_conversation_image` | 找到上次迁移讨论，导出交付章节，读回当时引用的图片。 |
| 管理工作区 | `hanaloom_workspace_action` | 打开项目目录、定位文件、初始化 Git、创建分支，或在核对差异后撤销指定改动。 |
| 管理 Agent 和账号 | `hanaloom_agent_tools`、`hanaloom_accounts`、`hanaloom_native_models` | 检查已安装的 CLI、版本、登录状态、额度和原工具提供的模型。 |
| 管理自定义模型 | `hanaloom_model_service`、`hanaloom_credentials_bind`、`hanaloom_preset_catalog` | 获取型号、查看分配和引用、测试连接、检查预设。只有在你明确授权时才应提交凭据，日常录入可直接使用 Hanaloom 设置页。 |
| 连接扩展和资料 | `hanaloom_extensions`、`hanaloom_search_settings`、`hanaloom_web_page` | 查找和导入技能、连接其他 MCP 服务、管理搜索连接、读取会话中已引用的网页。 |
| 使用已授权的界面 | `hanaloom_browser`、`hanaloom_desktop_control`、`hanaloom_control_history` | 确认当前授权，核对页面或窗口内容，查看会话内已有的操作记录。 |
| 协助维护 | `hanaloom_guide`、`hanaloom_diagnostics`、`hanaloom_run_cache`、`hanaloom_app_update` | 打开指南、查看脱敏诊断、检查缓存，或发起更新检查。安装前仍需你在桌面确认。 |

`hanaloom_model_service` 中获取目录、检查余额和测试模型是不同操作。读取配置不会自动发起模型推理。测试模型会向对应服务发送真实请求，可能产生费用。

## 创作工作台

从 BETA.5 起，外部客户端可以通过 `hanaloom_studio` 使用创作工作台的四项功能。请先从 `tools/list` 确认已安装版本支持此工具。每次传入 `sessionId`，并在 `query` 和 `action` 中二选一。写入还需「允许协作」和刚读取的 `expectedRevision`。

| 目的 | 调用顺序 |
| --- | --- |
| 平行创作 | `action.kind=parallel` 传 `goal` 和至少两个 `choices`。每项选择 `model` 或 `nativeModel`，可附 `direction`。返回的 `sessions` 是新建会话，`failures` 指明未启动的副本。通过 `query.kind=versions` 查看各版本的实际状态和用量。 |
| 对比与组合 | `compare` 传 `base`、`source` 两个版本 ID，或用 `current` 表示原项目。`inspect` 再加相对 `path`。将 `compare` 的 `stamp` 与选中的变更传给 `combine`，另存为新项目。每个 `pick` 带上 `source`、`path`、`before`、`after`。传回 `inspect` 的部分 `hunks` 可只取选中的片段，省略或传空数组表示整个文件。 |
| 项目时间旅行 | `checkpoint` 传 `title` 手动保存，可同时指定 `automatic`。`track` 传 `enabled` 开关自动保存。`history` 用 `before` 翻页，`replay` 传 `runId` 并用 `after` 续读。`fork` 用 `source` 和 `title` 创建副本。用户确认后才用 `restore` 传以 `current` 为底稿的 `stamp` 和一个历史 `pick`，先保存安全节点再改动当前项目。 |
| 决策记忆 | `remember` 传 `draft`，新建可加来源 `runId`，编辑传已有 `id`。`decisions` 读取当前决定，`overview=true` 可额外查看其他会话需要复查的条数。`acknowledge` 传 `id` 和最新 `observation`，`forget` 只删除指定 `id` 的决定。用户明确同意复议后，用 `revisit` 传 `id`、`text` 和唯一 `requestId`，在原会话继续。 |
| 多模型分歧 | `analysis` 默认查看最近讨论，也可指定同一会话的根 `runId`。`findings[].source` 是 `sources` 的零基下标。`proposal` 是当前方案编号，`unanimous` 只反映同版正式表态。`earlierObjection` 不属于当前异议。依据、假设和问题按本地规则提取，`omitted` 表示有省略。 |

例如，用当前会话已分配的两个模型从同一个项目起点创作。请替换版本号和各项占位符，运行会产生模型用量。

```json
{
  "sessionId": "<会话 ID>",
  "expectedRevision": 42,
  "action": {
    "kind": "parallel",
    "goal": "改写项目里的书店首页，保留原有营业时间。",
    "choices": [
      { "model": { "providerId": "<服务 A>", "modelId": "<型号 A>" }, "direction": "突出夜读活动" },
      { "model": { "providerId": "<服务 B>", "modelId": "<型号 B>" }, "direction": "突出本周新书" }
    ]
  }
}
```

用 `{"sessionId":"<会话 ID>","query":{"kind":"analysis"}}` 查看讨论。若要在旧版用户占比降到 3% 以下时复查原决定，可以另行保存以下条件。条件文件为项目内的普通文件，最大 4 MiB。

```json
{
  "sessionId": "<会话 ID>",
  "expectedRevision": 43,
  "action": {
    "kind": "remember",
    "draft": {
      "choice": "保留兼容层",
      "reason": "旧版用户仍占 8%",
      "alternative": "立即停用旧版",
      "rule": { "kind": "below", "path": "metrics.json", "pointer": "/usage/legacy", "threshold": 3 }
    }
  }
}
```

规则还支持 `above`、`changed`、`present`、`contains` 和 `date`。日期使用含时区的 RFC 3339 格式。提醒本身不会启动模型。仅查看授权下，工具目录只提供查询。查询可读取文件内容和团队公开记录，请只向可信客户端开放。

## 给集成开发者

先从 `tools/list` 读取当前权限下可用的工具和参数。下表右栏是传给工具的 `arguments`，尖括号里的值需要换成实际返回的标识。

| 工具 | 参数 |
| --- | --- |
| `hanaloom_state` | `{"view":"running"}` |
| `hanaloom_conversation` | `{"sessionId":"<会话 ID>","view":"results","runId":"<根运行 ID>"}` |
| `hanaloom_workspace` | `{"sessionId":"<会话 ID>","query":{"kind":"changes"}}` |
| `hanaloom_usage_overview` | `{"sessionId":"<会话 ID>"}` |

通过 `hanaloom_state` 传入 `{"view":"settings"}` 可以读取界面语言和主题。允许协作时，使用 `hanaloom_mutate` 提交 `setLanguage`（`language` 为 `system`、`zh-CN` 或 `en`）或 `setTheme`（`theme` 为 `system`、`light` 或 `dark`）。两项设置彼此独立，切换界面语言不会修改会话内容。

Windows x64 的设置视图还提供 `voicePack`，可查看语音包的安装状态和下载进度。下载和移除在桌面设置中进行。MCP 不提供录音入口，也不返回音频或未发送的听写文字。

涉及配置写入时，先读当前的 `revision`，再按工具契约传入 `expectedRevision`。遇到版本冲突请重新读取并核对改动。发送消息后如果连接中断，重传同一次请求时沿用原来的 `requestId`，避免重复启动。

## 授权和排查

- **关闭**会阻止外部访问。Hanaloom 内部的团队协作仍可使用。
- **仅查看**允许读取会话、记录和部分项目内容。读取到的内容可能被外部客户端传给它所使用的模型。只向可信客户端开放。
- **允许协作**还可创建任务、发送消息、管理模型与扩展等。权限针对当前 Windows 用户下的本地接入，作用范围包括已有项目。浏览器和桌面操控仍受具体授权限制。安装应用更新、确认方案并制作仍需在 Hanaloom 窗口确认。
- **找不到工具**时，检查客户端与 Hanaloom 是否在同一台 Windows 电脑、同一用户下运行。切换权限后刷新工具目录。程序移动或重装后重新复制配置。
- **能查看却无法启动**时，检查协作权限、成员选择的工具是否已安装，以及对应模型服务是否已分配。外部 Agent 发起的任务也受 Hanaloom 内的项目权限和并发设置约束。

Hanaloom 还可以调用其他 MCP 服务。在「设置 → MCP」添加服务，再在会话内选择允许成员使用的工具。这与上面的「外部客户端访问」是两个独立方向，可以按需分别开启。
