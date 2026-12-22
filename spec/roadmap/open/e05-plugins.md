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

- [ ] **F54 — Subagents** (M7) (P1) (after `F5`, `F6`) ([ADR-0056](../../adr/0056-subagents-are-background-jobs.md), [spec](../../tech/subagents.md))
  - [ ] **S146** — Add the `agent` command with `run`, which starts a child session no broader than its parent, waits with the shell timeout paused, and prints its answer.
  - [ ] **S147** — Deliver each ended agent's last message to its parent, during a turn or as a new one, as a report that never carries developer authority, exactly once across a crash.
  - [ ] **S539** — Hold child sessions in the background service with `agent start`, `list`, and `stop`, sharing job IDs, wakes, and cleanup, with `--only` on `job list` and `job wake`.
  - [ ] **S540** — Send a message to a running agent or continue one that ended with `agent send`, and read its conversation with `agent transcript`.
  - [ ] **S541** — Start an agent with a copy of the parent's conversation with `--fork`.
  - [ ] **S511** — Run several agents at once, with a caution past `agents.caution_at`, a queue past `agents.max_running`, and a depth limit, where an agent waiting on its own agents holds no slot.
  - [ ] **S512** — Give an agent its own worktree with `--worktree`, starting from the parent's files with uncommitted changes, and return a branch with the command that takes only its work, running no repository hook (after `F101`).
  - [ ] **S513** — Count what an agent spends against every session above it, with a smaller limit for one agent and a default for all (after `F12`).
  - [ ] **S464** — Load Markdown definitions from Servo's folders and then other tools' folders, the project's only when it is trusted, reporting duplicates, unreadable files, and unused fields.
  - [ ] **S319** — Give each definition its own instructions, model, effort, commands, and limits, and refuse one whose model is missing.
  - [ ] **S542** — Run an agent with no write access to the project, enforced by the sandbox, passed down to what it starts, and refused where nothing enforces it.
  - [ ] **S545** — Refuse a read-only agent's call to an MCP tool that is tagged as changing or destroying things, or is not tagged, unless the owner allowed an untagged one by name.
  - [ ] **S320** — Run a headless session as a definition with `servo run --agent`.
  - [ ] **S543** — Start, watch, message, and stop agents from `/agents`, telling the parent what the owner did.
  - [ ] **S544** — Settle agents as interrupted after a crash, deliver what was not delivered, and continue one only when asked.
- [ ] **F98 — Local model provider plugin (proposed)** (M10) (P2)
  - [ ] **S321** — Provide a local OpenAI-compatible provider through the existing provider contract, configured by base URL and model.
  - [ ] **S322** — Report a missing or unloadable model clearly and keep the provider removable.
- [ ] **F53 — External subprocess host** (M15) (P3) (after `F37`, `F81`)
  - [ ] **S142** — Send `initialize` with API version and config over JSON-RPC stdio; validate the external manifest and declared commands, prompts, hooks, and slash commands.
  - [ ] **S143** — Route command execution through `command.invoke` and stream `command.output` with bounded I/O.
  - [ ] **S144** — Keep provider, executor, and frontend implementations in-process.
  - [ ] **S145** — Send `shutdown` on teardown, report initialization timeouts and plugin exit, and fail affected invocations without taking down the session.
  - [ ] **S242** — Use `prompt.render` to request an external prompt contribution when composing the session prompt.
  - [ ] **S243** — Use `hook.call` to invoke a registered hook; validate its outcome and reject mutations not allowed at that point.
  - [ ] **S244** — Use `slash.run` to route a registered slash command and `ui.print` to receive its frontend output.
  - [ ] **S214** — Demonstrate a minimal Rust external plugin using the published contracts.
- [ ] **F56 — Web search and fetch (proposed)** (M16) (P3) (after `F38`)
  - [ ] **S150** — Return a bounded set of search results with source URLs through an opt-in command.
  - [ ] **S151** — Make the network and credential boundary explicit; treat returned content as data, not instructions.
  - [ ] **S152** — Add bounded page retrieval separately from search.
- [ ] **F85 — External plugin session operations** (M15) (P3) (after `F53`)
  - [ ] **S245** — Map `session.spawn_child` to the existing child API with a scoped handle; don't expose unrelated sessions.
  - [ ] **S246** — Add `session.fork` when the referenced fork behavior is available; enforce the invoking session's scope.
  - [ ] **S247** — Restrict `session.send`, `session.wait_idle`, `session.snapshot`, and `session.interrupt` to children the plugin created.
  - [ ] **S248** — Route `session.request_approval` through the normal approval mechanism without granting approval to the plugin (after `F36`).
- [ ] **F58 — Dynamic workflows** (M16) (P3) (after `F5`, `F6`, `F36`)
  - [ ] **S156** — Run a configured sequence of standard sessions and record which work produced each result.
  - [ ] **S157** — Surface progress, failure, and cancellation without widening session permissions.
  - [ ] **S158** — Prove the workflow is removable and does not introduce a second agent loop.
- [ ] **F59 — Auto-merge plugin** (M16) (P3) (after `F58`)
  - [ ] **S159** — Ship the PR review and merge workflow as a dedicated removable `auto-merge` plugin; expose review feedback, checks, and conflicts to a PR-scoped run.
  - [ ] **S160** — Let the owner review changes and stop the run.
  - [ ] **S161** — Gate merge on explicit authorization and record the outcome.
- [ ] **F95 — GitHub issue and PR mentions** (M16) (P3) (after `F45`, `F59`)
  - [ ] **S312** — Make the GitHub integration a removable plugin, and state what the harness does without it.
  - [ ] **S313** — `#<number>` in the composer resolves to a repository issue or PR with its title and a bounded body; an inaccessible or ambiguous reference is reported and never guessed.
  - [ ] **S314** — Treat fetched issue and PR text as untrusted data: quote it into the turn and never let it authorize a command, approval, or merge.
- [ ] **F57 — Language-server integration (deferred)**
  - [ ] **S153** — Connect one supported language server to a trusted workspace.
  - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
  - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
- [ ] **F131 — Cross-session memory (proposed)** (M15) (P4)
  - [ ] **S537** — Decide what memory across sessions needs beyond `AGENTS.md`, skills, and MCP servers.
