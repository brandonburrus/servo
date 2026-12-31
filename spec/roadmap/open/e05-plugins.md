---
type: Roadmap
title: "E5 Plugin Runtime: open"
description: "Unfinished features and slices of the Plugin Runtime epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E5 — Plugin Runtime: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e05-plugins.md](../delivered/e05-plugins.md)

- [ ] **F53 — External subprocess host (deferred)** (after `F37`, `F81`)
  - [ ] **S142** — Initialize external plugins over JSON-RPC stdio and validate manifests, commands, prompts, and hooks.
  - [ ] **S143** — Route command execution through `command.invoke` and stream `command.output` with bounded I/O.
  - [ ] **S144** — Keep provider, executor, and frontend implementations in-process.
  - [ ] **S145** — Send `shutdown` on teardown, report initialization timeouts and plugin exit, and fail affected invocations without taking down the session.
  - [ ] **S242** — Use `prompt.render` to request an external prompt contribution when composing the session prompt.
  - [ ] **S243** — Use `hook.call` to invoke a registered hook; validate its outcome and reject mutations not allowed at that point.
  - [ ] **S244** — Use `slash.run` to route a registered slash command and `ui.print` to receive its frontend output.
  - [ ] **S214** — Demonstrate a minimal Rust external plugin using the published contracts.
  - [ ] **S210** — Verify version negotiation and explicit refusal of incompatible external clients.
- [ ] **F85 — External plugin session operations (deferred)** (after `F53`)
  - [ ] **S245** — Map `session.spawn_child` to the existing child API with a scoped handle; don't expose unrelated sessions.
  - [ ] **S246** — Add `session.fork` when the referenced fork behavior is available; enforce the invoking session's scope.
  - [ ] **S247** — Restrict `session.send`, `session.wait_idle`, `session.snapshot`, and `session.interrupt` to children the plugin created.
  - [ ] **S248** — Route `session.request_approval` through the normal approval mechanism without granting approval to the plugin (after `F36`).
- [ ] **F57 — Language-server integration (deferred)**
  - [ ] **S153** — Connect one supported language server to a trusted workspace.
  - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
  - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
- [ ] **F194 — Reflection** (M20) (P4) (after `F58`, `F131`) ([ADR-0124](../../adr/0124-reflection-edits-memory-and-proposes-the-rest.md), [ADR-0159](../../adr/0159-reflection-runs-by-itself-and-is-set-up-on-a-page.md), [spec](../../tech/reflection.md))
  - [x] **S926** — Let a plugin whose manifest says so read the project's finished sessions without command output, and ask a model that it names one question, with a structured answer and a cost limit. Mark in the log which parts of a message came from keystrokes or Servo's voice input, and what `/undo` took back.
  - [x] **S927** — Reflect on one session, where code checks each quote and command that the model names and settles what may become a memory unasked, and edit memory with what it finds, undoable in `/memory`. It does so through a memory store in the SDK, and `memory.approve` takes `reflection` and `both`. A lesson from commands that may weaken security waits (after `S925`, `S926`).
  - [x] **S937** — Record which memories a session needed, and list the most needed ones first when not all fit, with room for important, new, and long unseen ones. `/memory` says why one is listed (after `S924`, `S927`).
  - [x] **S933** — Find by code, before a model is asked, which kinds of context files a project uses, which of them lead to the same text, which are not to be changed, and which hold enough of the project's instructions to get new ones.
  - [x] **S928** — Suggest lines in context files and rules for commands in `/reflect`, by the ordered list of kinds, and make one when the owner accepts it, uncommitted and with the project still trusted. One correction is enough, by the owner or the model itself. The same lesson is not suggested again for a place where the owner declined it. `reflection.changes` says which kinds are on. (after `S927`, `S933`).
  - [ ] **S1053** — Suggest skills and hooks too. A skill waits in a notebook until its job came up twice. Hooks wait until a handler can be found on `PATH` and run in the session's sandbox (after `S928`).
  - [x] **S938** — Talk a suggestion over with a model in a session that `/reflect review` opens, the only one with a `reflect` command, which revises a suggestion and cannot accept or decline it (after `S928`).
  - [x] **S929** — Find stale, doubled, and contradicted lines in the project's context files, in the background (after `S928`, `S933`).
  - [ ] **S934** — Suggest a workflow when the owner directs several agents, or rounds of judging and fixing, by hand, without scripts, with limits, and checked before it is shown (after `F58`, `S928`).
  - [ ] **S935** — Suggest an agent definition when the owner keeps describing the same helper by hand, such as a reviewer, or a change to the definition that covers it (after `S928`).
  - [ ] **S936** — Suggest an update to a ticket or other item that an MCP server gave and the owner corrected, and make it in a session that can run only that server's command, which asks with the exact change before each call that is not read-only. Keep the names and read-only tags of each server's tools between sessions (after `S928`).
  - [x] **S930** — Reflect in the background with `reflection.auto`, off by default, on sessions that have rested, within `reflection.day_cost` and with a model of a provider that had the session already. `/reflect` shows what came of it, and `/reflect setup` sets it up. It is released only after `S932` (after `S927`).
  - [ ] **S931** — Watch an accepted change for 30 days, and suggest a stronger kind when the owner has to repeat themself (after `S928`).
  - [ ] **S932** — Measure false and missed lessons with evals on long sessions that hold hidden instructions, before `reflection.auto` is released.
- [ ] **F176 — Loops (deferred)** (M20) (P4)
  - [ ] **S800** — Parked by the owner on 2026-12-28, until a use turns up that nothing else covers. Looking at something again after a while is `wake --in` (`F206`), work that comes back every day is an automation (`F100`), and work that goes on until it is done is a goal (`F175`). What would be left is repeating a prompt in one conversation, which grows with each round.
- [ ] **F220 — Project files of other harnesses (proposed)** (M20) (P3) (after `F48`) ([spec](../../tech/other-harnesses.md#project-files))
  - [ ] **S1069** — Read `.claude/CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.override.md`, and `.claude/rules/**/*.md` with `paths`, by the rules that context files have.
  - [ ] **S1038** — Put the files that `@path` names in a context file into the prompt, inside the workspace only, and name to the model each one that was not read.
  - [ ] **S1039** — Load agents from `.cursor/agents`, commands from `.claude/commands`, and servers from `.cursor/mcp.json`, each behind the project's trust.
  - [ ] **S1040** — Copy the ignored files that a trusted project's `.worktreeinclude` lists into each new worktree, and leave them out of what keeps an unused one.
- [ ] **F218 — Critic** (M21) (P5) (after `F54`) ([spec](../../tech/critic.md))
  - [ ] **S1041** — Look for problems in a plan or a change with `/critic`, in a read-only agent on a model from another company, which only the owner starts.
- [ ] **F223 — Claude Code and Codex as agents** (M20) (P4) (after `F54`) ([ADR-0167](../../adr/0167-an-agent-can-be-another-program.md), [spec](../../tech/program-agents.md))
  - [ ] **S1054** — Prove with the real programs that a task, a question about a command, a message on the way, a stop, and a continuation work, whether either runs inside Servo's sandbox, and what OpenAI's terms say. The ADR is accepted or dropped on this.
  - [ ] **S1055** — Ask the owner once in each project, with what Servo doesn't guard, let only the model's own line start one, and have `auto` review its task.
  - [ ] **S1056** — Run `@claude-code` as an agent in a worktree of its own, with its questions answered in Servo and its answer delivered to the session.
  - [ ] **S1057** — Run `@codex` the same way, and both at once.
  - [ ] **S1058** — Show both in `/agents` and as mentions in their own colors, with the plan in place of a price, and offer them for `/handoff` (after `S1052`).
- [ ] **F224 — Widgets** (M21) (P4) ([spec](../../tech/widgets.md))
  - [x] **S1059** — Mock an entry, a line in its five places, a page, the question before one is turned on, and `/widgets`, for the owner to approve. ([Mock](https://claude.ai/artifact/8Y7DsK9hstq8T5HiAEdJxN), approved 2026-12-30)
  - [x] **S1060** — Run a widget from `~/.servo/widgets` in the sandbox, and draw the rows it describes in the terminal within its limits. (`plugins/widgets/src/{run,hub}`, `cli/src/widgets`, `plugins/tui/src/widgets`)
  - [x] **S1061** — List, preview, turn on, and remove widgets with `/widgets`, and ask again when the files of one change. (`plugins/widgets/src/{slash,ask,store}`)
  - [x] **S1062** — Have the model make one with `/widgets new <words>`, check it with `widget check <folder>`, and [have the command only](../../tech/widgets.md#when-the-model-has-the-command) after that or once the user writes `widget`. (`plugins/widgets/src/{command,check,hooks}`)
  - [ ] **S1063** — Draw the same rows in the Mac app and the web interface (after `F66`, `F71`).
