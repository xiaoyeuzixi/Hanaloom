# Hanaloom user guide

## Start a chat

When you first open Hanaloom, a short tour shows you around. Move with the left and right arrow keys or **Back** and **Next**. Press Esc or choose **Skip** to leave. To take the tour again, click the question mark at the top right of the main window and choose **Restart tour**. The tour shows the controls available on the current page and keeps your draft.

Select a project in the sidebar and click the plus sign next to it to start a chat. Before working with local files, check the project folder under the chat title. You can also choose **New chat** and connect a folder later.

Choose an agent, model, and reasoning effort below the message box. Use the sliders icon to edit or preview the chat instructions and select skills and MCP servers. Press Enter to send or Shift + Enter for a new line. You can paste images and drag in files or folders.

While a team is working, Enter or the send button queues your message. Choose **Insert now** on a queued message to deliver it immediately. Ctrl+Enter inserts your draft, or the first queued message if the input is empty. Remaining messages go out in order as the team finishes each request. If work stops, pauses, or fails, the queue stays on hold until you send or remove the messages.

In **Settings → Appearance & updates**, choose **English** or **简体中文**. Language and theme each have their own **Follow system** setting. Switching the interface language leaves your conversations and prompts intact.

## Choose permissions

The permissions menu is under the chat title. Available options depend on the agent and project.

- **Read only** lets the agent inspect a project, explain code, or investigate a problem.
- **Workspace edits** lets it modify files in the connected project. On Windows, Claude Code uses PowerShell in a workspace sandbox when available. Otherwise, only file tools are available.
- **Full access** allows actions permitted by your current system account, including changes to files outside the project.

Manage network access, the built-in browser, and desktop control in **Settings → Built-in tools**. These options control Hanaloom tools and restrictions supported by the CLI. A terminal with full access can still connect to the internet directly.

## Create tasks and teams

Choose **New task** in the sidebar and pick the result you need. The examples at the top of the form cover everyday work and programming. They are for your reference and are never sent to members.

- **Brainstorm** generates ideas independently. Members cannot see each other’s messages or answers. Each final idea appears in the chat.
- **Plan Together** helps you choose an approach for a trip, a technical decision, or an incident review. Members review the same version of a plan. The result appears when everyone agrees. You can add constraints and ask for changes. Work stays read-only and requires no approval from you.
- **Plan then Build** works well for a database migration or API redesign. Once everyone agrees on the same plan, work waits for your approval.
- **Team Project** lets members start delivering against existing requirements, such as building and integrating a frontend and backend.
- **Agent Swarm** suits work that can be checked in parallel, such as compatibility testing across components. Choose it for 10 or more working members.
- **Single Agent** keeps one agent focused on a problem such as tracking down a state bug or refining an interaction.

In a chat, you can ask Hanaloom to create and save a team of 100 for the current project. You can also create a team manually in **Teams**. New teams inherit the current project, but you can choose a different folder. With write access, you can ask an agent to create a subproject and write its initial files. To launch a task immediately, specify the mode, goal, and participating members.

Use **Bulk add** to copy a member’s tools, model, permissions, skills, and prompts. Members can inherit, extend, or replace team prompts. For one conversation, you can append or replace instructions for the whole team or individual members. Click a member’s name to see the resulting instructions.

Saving a team or task does not start any agents. For a new task, choose members directly or open an existing team and select participants. The start button shows how many will run. Results appear in the chat. Open **View details** for the discussion, then select a member to inspect runs and tool calls. Single-agent tasks open the run history directly.

**Follow-ups and revisions** — Send a note in the same chat while the team is working. After the task ends, describe what you want changed to continue in the same chat and project. With a moderator, only the moderator receives your message and decides whom to involve. Otherwise each participant receives your exact words and decides how to respond. Brainstorming stays independent. A note during a task will never restart someone you stopped.

You can assign responsibilities or let members agree on them. **With moderator** adds an agent for coordination and summaries. Members can communicate directly. Their order in the roster does not determine who assigns work, writes code, or reviews it.

In **Plan then Build**, the team agrees on the design, steps, responsibilities, and acceptance criteria. Click the progress indicator above the message box to see the plan, who has read it, and any objections. When everyone agrees, click **Approve plan and build** once to start. To request changes, add your requirements in the same chat and let the team revise and review the plan.

Discussions have no fixed number of rounds or overall time limit. If five minutes pass without new participation, reading, a decision, or a resolved objection, the discussion pauses and explains why. Teammates can invite someone back after a failed or interrupted run, or if they left before responding. The team shares five wake attempts per member. If they cannot rejoin within 90 seconds, the discussion pauses. History and the existing plan are preserved. Teammates cannot wake a member you stopped manually.

Open **View plan** to read the original text. Adjust assignments in **Members and permissions** if needed. Approval starts work with the selected roster and allows project edits by default. Without a linked project, Hanaloom creates one under `Hanaloom/Projects` in your home folder. The original discussion stays read-only.

## Follow collaboration

Click **Usage** at the top right of a chat to see elapsed time, model usage, input, output, and cache hits. The initiating chat and linked task are counted separately. Switch between them in the same window. Team totals include all participants and count overlapping work time only once. You can inspect each message separately. Idle time between messages is excluded.

Your agent can handle the request or invite others. For an independent review, say who should check the work and what they should look for.

Open **Live activity** or **Replay** at the top of a chat to explore interactions. Select a member to see requests, exchanges, replies, and usage.

The activity list shows who contacted whom. Select an entry to see the direction of that exchange, or replay events in order. Dashed lines indicate waiting. Member cards show the current status during replay.

In a team chat, agents can invite authorized roster members or bring in temporary participants. Roster members use their own models. Temporary participants inherit the inviting agent’s provider and model.

Stopping one member leaves the others running. To stop everyone, open the runs list and choose **Stop all**. Files already written remain on disk.

Turn off **Hanaloom extension tools** in **Settings → Built-in tools** to use only native agent tools for new runs. Your saved extension settings are preserved.

## Creative studio

Open a saved chat and select the layers icon in the upper right. Connect a folder to work with project files. Team chats also offer discussion insights.

**Parallel creation** — Enter a shared brief, choose two or more versions and optionally give each a direction. Each uses model capacity and works in its own folder under `Hanaloom/Projects` in your home directory. In the version comparison, choose a base and switch sources to select whole files or non-overlapping text changes. Combining creates a new copy and keeps all originals. Run the project's own tests on the result.

**Time travel** — Save a snapshot before editing or turn on automatic snapshots. Hanaloom checks for changes when an agent finishes and the project is idle. Fork a snapshot into a new project and chat, or restore selected changes in one file. After confirmation, Hanaloom saves a snapshot before restoring. Compare again if files changed. Play back public events and check usage and elapsed time without rerunning commands or models.

**Decision memory** — Record a decision, its rationale and alternatives. Set a date or check a file’s presence, contents, changes or JSON value. For example, use `metrics.json` with pointer `/usage/legacy` and a threshold below `3`. Exactly 3 won’t trigger a reminder. A dot on the layers icon indicates decisions to review. Keep the decision or edit a follow-up message. A new model run starts only when you confirm sending.

**Discussion insights** — Compare votes on a single proposal, earlier objections, cited evidence and assumptions to verify. Filter by member, select a quote to read its source or open an earlier proposal alongside the current one. Save the result as an editable decision draft. Local rules may miss or repeat points. Brainstorming uses final replies only and keeps participants isolated.

Copies and snapshots include regular files. They skip Git metadata, common dependency folders, links, common credential files and untracked files ignored by a Git repository at the project root. Check for sensitive material in other files before copying. HTML previews support static inline layout with scripts and external resources disabled. Snapshots can only restore previously recorded content.

## Files and changes

Open the workspace at the top right to browse files, changes, and web pages. Click a file to preview it. Right-click a file or tab and choose **Show in File Explorer**, or focus the item and press Shift + F10. Right-clicking a background tab keeps the current page visible.

Review changes below the reply. Check the diff before undoing a change. If a file changed again after the run, resolve any conflicts first to protect newer work.

## Browser and desktop

Enable the built-in browser in **Settings → Built-in tools** to view pages in the workspace. With agent network access enabled, agents can search, read pages, and use browser tools. The page you select determines which page the main agent can control. Collaborators use separate pages.

To work with a desktop app, enable desktop control in Settings and select a specific window in the workspace. Disconnect when you are done. The window selected for the main chat is not automatically shared with other agents.

## Models and balances

Check or install CLIs in **Settings → Agent tools**. Open **Model services → Add service** and enter a name, protocol, endpoint, and API key. Choose **Fetch models** and select the models you want, or add a full model ID manually. Choose at least one compatible agent and click **Add and assign**. For an existing service, choose **Edit service** to update the connection, models, and assignments together. Cancel to discard changes.

If you sign in locally, check your account and available quotas under **Accounts & quotas**.

Model services display balances. Open the details for a breakdown, or use the refresh button to check again. Usage comes from model requests. Figures the service does not report are marked as unknown. Click the agent name next to a reply to inspect usage and activity for that run.

## Skills and MCP

Import and enable skills in **Settings → Skills**, then select them in the agent settings for a chat. Enabled MCP servers provide tools within the current scope.

**External client access** in **Settings → MCP** controls whether other local apps can read or operate Hanaloom. Enable it when connecting an external client. Agents in a chat can work with each other while external access is off.

## Find chats

The sidebar groups chats by project. Use **All chats** to search titles and messages or browse archived chats. The chat menu lets you rename, archive, or delete a conversation. Use the export button to save selected content as Markdown.
