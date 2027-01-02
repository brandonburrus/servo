# Technical specs

How Servo is built, split by topic. Begin with the
[architecture](../ARCHITECTURE.md) for constraints and the crate map, then read
the topic that owns the contract you are changing.

## Agent core

* [Agent loop](agent-loop.md) - The fixed agent loop, the bash tool, progressive command disclosure, and how the system prompt is assembled.
* [Providers](providers.md) - The Provider encoder contract, retry policy, prompt caching, and how a model id resolves to a named endpoint.
* [Provider APIs](provider-apis.md) - The built-in messages, responses, interactions, and generate_content encoders: how each carries the conversation, thinking, effort, caching, files, and structured answers, and when thinking can be sent back.
* [GitHub Copilot](copilot.md) - The copilot plugin: Copilot's models and Copilot Fusion through GitHub's own runtime, how a conversation is kept and rebuilt, what reaches Servo from each Fusion step, sign-in, cost, and failures.
* [ChatGPT plans](chatgpt-plans.md) - The planned sign-in with a ChatGPT plan: how OpenAI lets local tools use a person's plan, how it would fit Servo's providers, and what the plan can't do.
* [Provider setup and backup models](provider-setup.md) - The guided setup, built-in provider presets, local server detection, key storage, the servo provider and /provider commands, the /model picker, and backup models.
* [Executors and sandboxing](executors.md) - The Executor seam, the `none`, `macos`, and `linux` executors, network policy and denial audit, and the planned Docker sandbox.
* [Sessions and storage](sessions.md) - Session filesystem layout, the authoritative event log, crash recovery and resume, and the SessionHandle API a frontend drives.
* [Configuration](config.md) - Config layering, provider definitions, model resolution, environment overrides, and the keys only user config may set.

## Surfaces and extension

* [Surfaces](surfaces.md) - The CLI command surface and the frontend contract: `servo run`, the TUI, and the session host.
* [Plugin system](plugin-system.md) - Harness plugins and the `servo-agent-plugin-sdk` contract they are written against: plugin lifecycle, contributions, hook points and ordering, and how the built-in plugins use it.
* [Building agents in code](agent-sdk.md) - The crate servo-agent-sdk for building your own agents, in Rust, TypeScript, and Python: the types Agent and AgentLoop, what bash can reach in each, opt-in memory, jobs, and subagents, and the developer's own tools.
* [Agent Plugins](agent-plugins.md) - Support for Agent Plugins, built: installing plugins made for coding agents, in the format of the Agent Plugins specification, Claude Code's, and GitHub Copilot's, their approval and updates, and how their skills, MCP servers, hooks, agents, and commands run.
* [Other harnesses](other-harnesses.md) - The files of other coding agents: which project files Servo reads beside AGENTS.md, and /import, which copies a person's own setup from six other tools.
* [MCP client](mcp.md) - The mcp plugin: server configuration and scopes, the mcp-<server> commands, stdio, Streamable HTTP, and legacy SSE connections, OAuth, and the servo mcp and /mcp surfaces.
* [GitHub references](github.md) - The github plugin on gh's login: composer #<number> references, the completion list of the repository's issues and PRs, the bounded reference text the model reads, and what the harness does without it. Signing in to GitHub from an app, and pull requests by branch.
* [Auto-merge](auto-merge.md) - /auto-merge: its settings and defaults, which pull requests it follows, what wakes the model and how it pushes and answers, whose comments count, and when a merge needs the owner's yes.
* [Goals](goals.md) - /goal: how a session keeps working until what the owner asked for is true, who decides that it is, how it waits without spending, and when Servo stops and asks.
* [Agent visibility](visibility.md) - The /diff, /cost, and /usage screens, the cost and line counts of the title line, terminal notifications, and the headless limit, structured answer, and unsaved session flags.
* [Memory](memory.md) - The memory plugin: what the model keeps from one session to the next, the `memory` command, the index a new session starts with, approval, the line in the transcript, and the `/memory` page.
* [Reflection](reflection.md) - The reflection plugin: how Servo learns from finished sessions, what counts as evidence, which kind of change a lesson becomes, upkeep of the project's context files, and the `/reflect` page where the owner decides.
* [Usage records](usage-records.md) - The records that bring /usage closer to a provider's bill: side questions, titles, and requests that were cut off, the price of one-hour cache writes, and what stays when a session is deleted.
* [Permissions](permissions.md) - The permission check: command and file rules, the all and manual modes, how the owner answers and what a session remembers, headless runs, and questions from agents.
* [Auto permissions](auto-permissions.md) - The auto mode: which commands a reviewing model checks, what it sees, how a flagged command is refused and then asked about, the owner's policy, and decision models such as Jev.
* [Fork worktrees](fork-worktrees.md) - The isolation of session forks: each fork's own git worktree, which version of the files it starts with, bringing its work back, and cleanup.
* [Starting and resuming sessions](starting-sessions.md) - Start options: resuming from bare servo with -r, sessions found from anywhere in a checkout, --cwd, model and worktree flags for the terminal, and further options such as --read-only, --fork, --trust, and --simple.
* [Sessions screen](sessions-screen.md) - The /sessions screen: every running session and this project's saved ones in one place, switching without stopping anything, a preview that sends and answers, and starting one in the background.
* [Session library](session-library.md) - The ways to find, export, archive, and delete sessions: one search over everything said, prompt recall, Markdown and JSON export, and deletion that never loses a worktree.
* [Handoff](handoff.md) - How a long session hands its work to a fresh one, an agent, or a workflow, with a starting message that the owner edits before it is sent.
* [Storage and memory limits](storage.md) - The limits on what Servo keeps on disk and in memory: the session storage limit, what is trimmed and when, the owner's control over it, and the bounds on a running process.
* [Named shells](named-shells.md) - The shell parameter of the bash tool: commands that name a shell share a folder and exported variables, kept by Servo between fresh processes.
* [Detached sessions](detached-sessions.md) - The split of a session from its terminal: a host process for each session, /detach and coming back, several surfaces at once, servo run --detach, sending from a script, and the connection they share.
* [Subagents](subagents.md) - The agents plugin: the `agent` command, agents as background jobs, definition files, read-only agents, worktrees, shared budgets, and the `/agents` page.
* [Long commands](long-commands.md) - What happens when a `bash` call reaches the default time limit: it goes on as a background job, with its output, its permissions, and a wake.
* [Wakes](wakes.md) - The `wake` command: how the model waits for background commands and agents, which jobs a wake covers, waking on a time or on output, and how a job's end is told once.
* [Messages between sessions](session-messages.md) - The `session` command: how one session asks, messages, and waits for another, the `&` mention, whose limits hold after a message, and how an exchange ends.
* [Questions of the model](questions.md) - What `ask-user` can ask besides one plain question: several questions in one box, a recommended choice, a preview for each choice, and a question that waits while the model goes on.
* [Plans](plans.md) - Plan mode: how the sandbox holds the project until the owner approves a plan, which ignored folders stay writable, the tasks of a plan and when the model is reminded of them, and the scratch folder of a session.
* [Agent mentions](agent-mentions.md) - The `@agent` mention in the prompt field: what counts as one, and what the main session, which does the delegating, is told.
* [Critic](critic.md) - `/critic`, a read-only agent on a model from another company that looks for problems in a plan or a change when the owner asks.
* [Claude Code and Codex as agents](program-agents.md) - @claude-code and @codex: how a session hands a task to the owner's own Claude Code or Codex, what Servo can and can't guard there, and how the answer comes back.
* [Widgets](widgets.md) - Small programs that an owner asks Servo to make, which add an entry, a line, a page, or a command to the interface, and run in the sandbox without a say in permissions.
* [Terminal attachments](terminal-attachments.md) - The ways to attach an image, a PDF, or a recording from the terminal: a key that reads the clipboard, a pasted path, and an @ mention, with the placeholder the field shows.
* [Pictures for the model](pictures.md) - The `view-image` command and pictures from MCP servers: which files the model may look at, how a picture is made to fit, and what happens where one can't go.
* [Vim-style editing](vim-editing.md) - The modal editing of the prompt field: the modes, the commands, what Esc does in each mode, and how the mode is shown.
* [Title line and status line](title-and-status-rows.md) - The tui.components keys: the templates and owner programs of the terminal's first and last row, and who may configure them.
* [servo rpc](rpc.md) - The servo rpc command: one process that an app in any language starts and talks to, for every session, the conversation as finished blocks, and what an app would otherwise read from Servo's files.
* [Web interface](web.md) - The planned servo web: sessions and conversations in a browser and on a phone, sign-in with a one-time link and a key in place of a cookie, passkeys, access through Tailscale or SSH only, push notifications, and the changes and agents of a session.
* [Editors](editors.md) - servo acp: Servo as an agent inside Zed, JetBrains IDEs, and other editors through the Agent Client Protocol, how a conversation, its questions, and its changes look there, trust in an editor, the MCP servers an editor brings, and what the protocol leaves out.
* [Automations](automations.md) - Automations: a file that says what starts a task and where it goes, checks that a model can write, dispatch between sessions, limits and permissions for runs nobody watches, and the small service that starts them.
* [Workflows](workflows.md) - Workflows: a folder with a Markdown file that says which agents, commands, and questions run and in what order, typed results between steps, groups that a script grows, repairs and changes while one runs, its diagram, and the Python helper.
* [Canvases](canvases.md) - The canvases beside the conversation: pages the model makes and those of plugins, the locked frame both run in, the canvas command, what a page may do, the views of MCP servers in the conversation, the sites they may load from, and notes on them.
* [Browser canvas](browser.md) - The browser canvas: a part of the Mac app only, embedded Chromium that the model drives with one command, which sites it may open, what stays with the owner, taking over, how requests are held to that, and how Chromium is delivered.
* [Computer use](computer-use.md) - The planned computer command: how the model opens, reads, and uses a Mac app or an iOS app that the session built, where that app runs, how the owner turns it on and stops it, what the owner is asked, which macOS permissions it needs, and what a prototype showed and has yet to show.
* [Linked files](linked-files.md) - The planned work on files that link to each other: Obsidian's Markdown in the file view, a docs page on vaults, a graph of a project's Markdown files, and an index of its code as a graph.
* [Linux app](linux-app.md) - The Linux app, which is being built: the Mac app's Tauri shell and page on Linux, with notifications, a .deb package, and updates.
* [Mac app](mac-app.md) - The Mac app, which is being built with Tauri: its window, sessions by workspace, how a conversation is shown and driven, files, terminals, pull requests, voice, the inspector, settings, approvals, notifications, the menu bar and quick window, and how it carries and updates Servo.
* [Web search](web-search.md) - The search command: Exa's free trial and the halt when its limit is reached, how the owner sets up Exa, Firecrawl, Tavily, or SearXNG, what the model is told, privacy, and failures.
* [Web pages](web-pages.md) - The fetch command: how a public page becomes Markdown, what is printed and what is kept in a file, which addresses need no permission check, what is never opened, and when a page comes through the owner's search service.
* [Voice input](voice.md) - The voice plugin: how speech becomes editable prompt text, its configuration, model download, privacy rules, and failure behavior.
* [Protocols](protocols.md) - Wire and log formats: the dispatcher protocol, the event schema, the planned session connection, and the external plugin protocol.
* [Extension design notes](extensions.md) - How planned capabilities map onto the existing seams: commands, hooks, executors, providers, and the session API.

## Delivery

* [Distribution and updates](distribution.md) - Release binaries, the install script, servo update, servo uninstall, and the daily version check: how each file is built, checked, and put in place, and what is never replaced.
* [GitHub Action](github-action.md) - The GitHub Action: running a Servo task in a workflow, who may start it, what it can reach on a runner, and how its answer and changes get back to the repository.
* [Quality gates](quality.md) - Performance targets, failure modes and recovery, security posture, testing strategy, and rollout with observability.
* [Documentation site](docs-site.md) - The public docs site at getservo.dev: content model, versioned archives, search, validation, and GitHub Pages deployment.
