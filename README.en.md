<p align="center">
  <img src="app/icon.png" width="84" height="84" alt="Hanaloom">
</p>

<h1 align="center">Hanaloom</h1>

<p align="center"><a href="README.md">简体中文</a> · <strong>English</strong></p>

<p align="center"><strong>Start a task in your favorite agent. See the whole team at work in Hanaloom.</strong></p>
<p align="center">
  <a href="https://github.com/xiaoyeuzixi/Hanaloom/releases/tag/v0.1.0-BETA.9"><strong>Download for Windows x64 · BETA.9</strong></a>
  &nbsp; · &nbsp; <a href="#connect-your-agent-to-hanaloom">Connect via MCP</a>
  &nbsp; · &nbsp; <a href="#getting-started">Get started</a>
  &nbsp; · &nbsp; <a href="#build-from-source">Build from source</a>
  &nbsp; · &nbsp; <a href="#contributing">Contribute</a>
</p>

**macOS source preview** · On Apple Silicon, install Xcode Command Line Tools, Node.js 24 with npm, and Rust 1.98 or newer. From the current main branch, run `npm ci` and `npm run build:installer`, then open `target/release/bundle/macos/Hanaloom.app`. The app uses local ad hoc signing and stores provider keys in Keychain. It has not been notarized. The external MCP server, embedded browser, desktop control, dictation, tray mode and in-app updates below are Windows-only.

Hanaloom is an open-source Windows workspace for AI agents and a **local Model Context Protocol (MCP) server**. From Codex, Claude Code, or another client that supports local MCP servers, you can ask Hanaloom to put a team together, start a task, check progress, and bring the results back into the same conversation. The desktop app and your client share the same projects, conversations, and task history.

**Mix models from different providers on one team.** Pick the agent tool, model, and provider for each member. For a dashboard, you might ask a reasoning model to define the metrics, a coding model to build the API and charts, and a vision model to inspect the preview for overlapping labels or poor contrast. They can message each other, make changes in the same project, and check the fixes.

You can give one agent a goal and let it decide whom to invite, how to divide the work, and whether to add a moderator. You can also specify the roles and acceptance criteria yourself or configure each member in the desktop app. Try one of the [team examples](#three-ways-to-build-a-team) below.

## Connect your agent to Hanaloom

Suppose you're adding data exports to an app in Claude Code. Once you've connected Hanaloom, try this request in your existing conversation.

> Use Hanaloom to create a **Plan then Build** task in this project. Have the team compare CSV and JSON, accounting for Chinese column names, privacy, and recovery from failed exports. Show me the plan everyone agrees on and wait for my approval before building it.

While the team works, Enter or the send button queues your message. Messages go out in order as the team finishes each request. Choose **Insert now** on a queued message or press Ctrl+Enter to send your draft immediately. With an empty composer, click the send button again or press Ctrl+Enter to insert the first queued message. If the team stops, pauses, or encounters an error, pending messages stay on hold.

After delivery, request changes in the same conversation. If the team has a moderator, only the moderator receives your message and decides whom to involve. Otherwise, each original member receives it and decides how to respond.

Open Hanaloom to see messages and tool calls. Once everyone agrees on the same revision, select **Approve plan and build** in Hanaloom. When the task finishes, your original agent can retrieve the result, Git diff, elapsed time, and model usage, then review the code or write release notes.

| Goal | What to ask your agent |
| --- | --- |
| Check progress | “Look at the tasks running in Hanaloom. Who's still working, and what needs my approval?” |
| Add a requirement | “In the team's existing conversation, ask them to keep the Chinese column names in exports.” |
| Pick up earlier work | “Find yesterday's export conversation. Read the agreed plan and the diff, then list the missing tests.” |
| Check usage | “For this task alone, summarize elapsed time, input and output tokens, and cache hits.” |

### Set up the connection

1. In Hanaloom, open **Settings → MCP → External client access**. Start with **Read only**.
2. Open **Connection settings** and select **Copy configuration**. Add a local `stdio` server named `hanaloom` to your client. Use the executable path from `command` and pass `--mcp` as its argument. Clients that accept `mcpServers` can use the copied entry directly.
3. Reconnect the client and try this read-only request.

> Call `hanaloom_state` with `{"view":"summary"}`. Tell me the current access level and which project is selected.

To create tasks or send messages, choose **Allow collaboration** and refresh the client's tool list. Hanaloom exposes up to 31 MCP tools with the `hanaloom_` prefix, depending on permissions. A local client can start the service in the background even when the Hanaloom window is closed. You can also connect other MCP servers for agents inside Hanaloom to use.

Codex and Claude Code can launch Hanaloom locally over `stdio`. Custom apps in ChatGPT on the web require a remote MCP connection. The current Hanaloom installer provides a local server only. The [MCP guide in Chinese](docs/MCP.md) includes PowerShell commands, permission details, and request examples.

## Three ways to build a team

### Let a single agent assemble the team

Start a single-agent conversation without linking a project. Choose an available model, enable **Hanaloom tools**, and allow workspace edits. Describe the outcome and how you'll check it.

> Create a separate project for an offline home inventory app. It should filter items by room, import and export data, and undo accidental deletions. Decide how many teammates to invite, what each should do, and whether you need a moderator. Create the team and start the task. Tell me how to open the app and which features you've verified.

If the conversation has no linked project, Hanaloom creates a project directory under `Hanaloom/Projects` in your home folder. If a project is linked, the team uses it by default. You can request a separate subproject. Open the project in Hanaloom to see the files, team messages, and final result.

### Specify roles and decide when to start

> Create a **Team Project** in this repository with three contributors and a separate moderator. Assign the export button to the frontend developer and CSV generation to the backend developer. Give the tester read-only access to check Chinese column names, empty datasets, and error messages. Save the team and task, then wait for me to start it.

> Run a read-only review of this repository. Start an **Agent Swarm** with 12 reviewers, each covering a different module, plus a moderator to consolidate the findings. Merge duplicates and include the file location, reproduction steps, and impact of each issue.

Teams created in a conversation inherit the initiating agent's tool, model, and provider by default. Members cannot exceed that agent's permissions. You can save just the roster, save a task for review, or ask the agent to start it immediately. To mix models, configure members individually in the desktop app.

### Configure a team in the desktop app

1. Open **New team**. Add members individually or use **Bulk add** to reuse a configuration. Set a shared prompt, then select each member to choose their name, tool, model, permissions, skills, and individual prompt.
2. Select **Create task with this team**. Choose a project, describe the goal, and select the members for this task. In modes that support a moderator, configure that agent separately. You can also assemble a one-off team in **New task**.
3. Save the configuration or start the task. You can reuse a saved team and add instructions for each new task.

Here's one way to staff a dashboard project. You can also let the agents decide how to share the work.

| Role | Model strengths | Responsibility |
| --- | --- | --- |
| Requirements analyst | Reasoning and reading long documents | Define the metrics and specify how to handle missing data, duplicates, and time zones. |
| Developer | Coding and tool use | Build the API, charts, and filters, then share a working preview with the team. |
| Visual reviewer | Image input and layout analysis | Inspect the preview and point the developer to obscured labels, unclear hierarchy, and color issues. |
| Tester | Finding edge cases and checking logic | Verify calculations and interactions against the requirements, retest fixes, and list open issues. |

![Hanaloom's New task window with controls for the task mode, project, and team members](docs/images/task.en.png)

## Getting started

1. Download `Hanaloom_0.1.0-BETA.9_x64-setup.exe` from the [BETA.9 release page](https://github.com/xiaoyeuzixi/Hanaloom/releases/tag/v0.1.0-BETA.9). Back up important data before upgrading. See the [installation guide](INSTALL.md).
2. In **Settings → Agent tools**, detect existing tools or follow the prompts to install a CLI. Setup checks Node.js and npm. If either is missing or incompatible, Hanaloom downloads and verifies a private copy without changing the system PATH. Where supported, use your existing CLI account.
3. To add a provider, open **Model services**. Enter the endpoint and credentials, fetch and select models or enter model IDs manually, then select compatible agents. Choose **Add and assign**. Use **Edit service** to update the connection or add models later.
4. Start a conversation and choose a tool, model, and access level. Link a project for file access. For collaborative work, open **New task** or ask your agent to create a team.

In **Settings → Appearance & updates**, choose **English**, **简体中文** or **Follow system**. You can also set the theme to follow Windows independently. Changing the language leaves messages, prompts, and project names intact.

**Offline dictation** is optional and available starting with BETA.3. In **Settings → Appearance & updates → Voice input**, download the Chinese and English pack (about 136 MiB). The installer includes neither the speech engine nor the model. After verification, click the microphone beside Send and speak in either language or mix both. Click the checkmark to keep the text in your draft or press Esc to cancel. You can edit the text before sending. Audio stays on your device and recordings are never saved. Removing the pack hides the microphone.

You supply your own model access. Your provider determines pricing, quotas, available models, and how it handles your data. See the [English user guide](app/src/features/window/usage-guide.en.md) for a walkthrough of the desktop app.

## Choosing a task mode

| Mode | When to use it | Everyday and programming examples |
| --- | --- | --- |
| **Single Agent** | One agent can focus on the details from start to finish. | Edit an article, refine an animation, or track down a subtle bug. |
| **Brainstorm** | You want independent ideas. Members cannot see each other's messages or answers. | Name a product, choose an event theme, or explore new interactions. |
| **Plan Together** | Compare options in a read-only discussion. The team delivers the plan once everyone agrees on the same revision. | Plan a trip, choose a technology, or review an incident. |
| **Plan then Build** | Agree on a plan first. You can add requirements or approve the team's plan before work begins. | Organize an event, redesign an API, or migrate a database. |
| **Team Project** | Several parts of a well-defined project can progress in parallel and benefit from peer review. | Write a research report, integrate a frontend with an API, or test changes across modules. |
| **Agent Swarm** | Split a large batch of independent checks across reviewers and combine their findings. | Analyze a document collection, check component compatibility, or audit a large repository. |

Standard team tasks support up to 9 contributors. For 10 or more, use an Agent Swarm. A swarm can include up to 400 members, counting the moderator. **How many agents can work at once?** That depends on your local settings, the CLIs, and provider quotas.

Where supported, you can add a moderator to coordinate work and summarize results. Members can still communicate directly. You and the agents decide who does what. Brainstorming stays independent. The main conversation shows the final result. Open **View details** to follow the process behind it.

## Features

### Creative studio

Open a saved chat and select the layers icon in the upper right. External clients can use all four features through [the `hanaloom_studio` MCP tool](docs/MCP.md#创作工作台).

- **Parallel creation and composition.** Give several models the same starting files and a writable copy each. Compare their results side by side, select the colors from one version and the copy from another, and save a new project while keeping the originals.
- **Project time travel.** Save snapshots manually or capture changes automatically when an agent finishes and the project is idle. Replay events, review elapsed time and usage, fork a snapshot, or restore selected changes within a file.
- **Decision memory.** Record a choice, the reasoning behind it, and alternatives. Get a reminder when a date arrives or a metric in a file crosses a threshold. The original chat resumes only when you confirm the follow-up message.
- **Discussion insights.** See who approved the current proposal and who objected to earlier versions. Follow an excerpt back to the original message to check evidence and assumptions. Local rules can miss or repeat points. Only explicit votes on the same proposal count toward consensus.

See the [user guide](app/src/features/window/usage-guide.en.md#creative-studio) for file exclusions, static previews, and restore safeguards.

### Use different tools in one project

- **Agent integrations.** Hanaloom supports Codex, Claude Code, DeepSeek Harness, Gemini CLI, Kimi Code, Qwen Code, OpenCode, Pi, Cline, CodeBuddy, ZCode, and GitHub Copilot CLI. Check Settings for the sign-in methods, protocols, models, and permissions available with your installed tools.
- **Custom model providers.** Hanaloom works with OpenAI-compatible Chat Completions and Responses APIs, as well as Anthropic and Gemini protocols. The bundled catalog covers models released in 2026. Common date suffixes can share reference settings with the model family. Requests retain the provider's full model ID.
- **Per-member settings.** Set default prompts, skills, permissions, and models for teams and individuals. You can append or replace instructions for a single conversation and preview the effective prompt before starting.
- **Conversation history.** Link local projects, search past messages, archive conversations, and export Markdown. Inspect elapsed time, input and output tokens, cache hits, and provider-reported quotas for individual runs or across runs.

![Enter a provider endpoint, choose models, and assign them to agents on one screen](docs/images/models.en.png)

### How teammates work together

Imagine a tester finds that the export button hides the error message and the API returns the wrong status code. The tester can send separate reproduction steps to the frontend and backend developers. They can agree on the error fields in group chat, fix both sides, and ask the tester to verify the result. A moderator can coordinate assignments, resolve conflicts, and summarize progress.

- See who sent each message in the live collaboration view or replay it later. Zoom in, select a member, inspect tool calls, and stop one member or the entire group.
- Preview files and web pages, inspect Git changes, and review diffs before undoing edits. Check conflicting file contents before proceeding.
- Keep discussing a plan if anyone objects. When you add requirements, everyone reviews the revised plan again. If discussion stalls, Hanaloom preserves the record and shows what is blocking progress.

### Tools available inside a conversation

Agents in Hanaloom can use the following 20 tools as needed. Task mode, permissions, and enabled capabilities determine which ones are available. External clients use a [separate set of MCP tools prefixed with `hanaloom_`](docs/MCP.md#一个任务从创建到交付).

| Purpose | In-session tools | What agents can do |
| --- | --- | --- |
| Prepare a project | `project_create`, `project_git` | Create directories and initial files, reuse a Git repository, or initialize one locally without committing or pushing changes. |
| Assemble a team | `team_save`, `task_create`, `task_start`, `task_read` | Save a roster or add members in bulk, choose a mode and moderator, start the task, and track it. |
| Talk to teammates | `agent_list`, `team_chat`, `agent_send` | Check availability, share assignments and API decisions in group chat, or send a private report. |
| Collect results | `agent_wait`, `agent_read` | Wait for a member or the whole team, read private messages, and retrieve shared results. |
| Invite or recover members | `agent_start`, `agent_stop`, `agent_wake` | Invite teammates, stop agents they invited, wake eligible members after a failure, or request a specific fix. Agents cannot wake a member you stopped manually. |
| Agree on a plan | `team_plan` | Read, propose, and revise a plan. Record each member's approval or objection and review any new revision. |
| Research | `web_search`, `web_read` | Find sources and read page content to check facts and compare options. |
| Verify work | `project_preview`, `browser_page`, `desktop_window` | Preview an existing project entry point, test interactions and requests, and inspect or operate authorized pages and windows. |

In Brainstorm mode, members can use `team_chat` only to receive your updates. Their ideas remain private from one another. Both planning modes require agreement on one revision. Only Plan then Build waits for your approval to begin implementation.

### Optional capabilities

| Capability | How it works |
| --- | --- |
| Skills and MCP servers | Import and enable skills, connect MCP servers, and choose which capabilities to make available in a conversation. |
| External clients | In **Settings → MCP**, choose Off, Read only, or Allow collaboration. Copy the local connection settings. Clients and the desktop app share projects, conversations, and settings. |
| Web search | The default search engine is [Mwmbl](https://github.com/mwmbl/mwmbl). You can also connect a self-hosted [SearXNG](https://github.com/searxng/searxng) instance or the [DeepSeek Search API](https://api-docs.deepseek.com/guides/search/). |
| Browser control | [Playwright](https://github.com/microsoft/playwright) powers browser actions and project previews. You choose which pages an agent can operate. |
| Desktop control | Set up [Windows-MCP](https://github.com/CursorTouch/Windows-MCP) when needed, select a window to share, and disconnect when you're done. |

## Data, permissions, and updates

Project files and conversation history stay on your computer. Hanaloom stores the model service keys it manages in Windows Credential Manager. When you use an online service, the selected model or tool may receive task text, files, page content, or window content. Authorize only the services and windows you trust.

Start with **Read only** and switch to **Workspace edits** when necessary. With full access, terminal commands may reach files outside the project and connect to the internet. Commit or back up important work before making major changes.

Official installations check GitHub Releases for updates. BETA and stable releases follow the same version sequence. Open **Settings → Appearance & updates** to upgrade. Hanaloom verifies the update signature after downloading and asks for confirmation before installing and restarting. **The BETA installer has no Windows Authenticode publisher certificate.** If Windows shows an unknown publisher warning, check the download source and compare the installer's SHA-256 hash with `SHA256SUMS.txt` from the same release. The [installation guide in Chinese](INSTALL.md) includes a PowerShell check.

## How Hanaloom is built

| Location | Responsibilities |
| --- | --- |
| [`app/src`](app/src) | React 19, TypeScript, and Vite for conversations, tasks, collaboration views, settings, and light and dark themes. |
| [`app/src-tauri`](app/src-tauri) | Tauri 2, Rust, and WebView2 for windows, system integration, MCP, installation, and updates. |
| [`crates/hanaloom-core`](crates/hanaloom-core) | Rust and SQLite for projects, conversations, tasks, permissions, plan revisions, and usage records. |
| [`crates/hanaloom-integrations`](crates/hanaloom-integrations) | CLI adapters, model providers, skills, search, desktop tools, and connections to external services. |
| [`catalog`](catalog) | Model capability references and their sources. |

The desktop UI and external MCP server share the same Rust application logic. Hanaloom generates frontend contracts from Rust types. Users and agents choose the tools, models, and division of work.

### Build from source

On Windows x64, install Git, Node.js 24, the Rust 1.98 or newer MSVC toolchain, the Visual Studio Desktop development with C++ workload, and WebView2. Run the following commands in PowerShell to start the development app.

```powershell
git clone https://github.com/xiaoyeuzixi/Hanaloom.git
Set-Location Hanaloom
npm ci
npm run dev
```

To build an installer, run `npm run build:installer`. The [installation guide](INSTALL.md) covers builds, download verification, and startup problems. See the [BETA notes](docs/RELEASE_STATUS.md) for the tested platforms and known limitations. Both guides are in Chinese.

## Contributing

Report problems or discuss ideas in [Issues](https://github.com/xiaoyeuzixi/Hanaloom/issues), or open a [pull request](https://github.com/xiaoyeuzixi/Hanaloom/pulls) from your fork. Include reproduction steps and verification results. For interface changes, screenshots showing the change are welcome once you've removed any private information. Every pull request requires code review and explicit approval from the repository owner before merging.

[Contributing guide (Chinese)](CONTRIBUTING.md) · [Security reports (Chinese)](SECURITY.md) · [MIT license](LICENSE) · [Third-party notices](docs/THIRD_PARTY.md)

**QQ community group · 1093399154**
