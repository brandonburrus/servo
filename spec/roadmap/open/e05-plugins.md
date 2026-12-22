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

- [ ] **F99 — Project instruction bootstrap** (M4) (P3) (after `F48`) — slash only: the draft needs a reviewer, so there is no CLI twin.
  - [ ] **S334** — `/init` scans the workspace for build, test, and lint entrypoints plus existing instruction files, and proposes an `AGENTS.md` draft for review before anything is written.
  - [ ] **S335** — `/init` in a workspace with an existing `AGENTS.md` proposes a merge rather than a replacement, showing each added or changed section before it is written.
  - [ ] **S336** — Report which files each inferred instruction came from, and refuse to clobber a section it did not author.
- [ ] **F54 — Subagent command** (M7) (P2) (after `F5`, `F6`)
  - [ ] **S146** — Provide an `agent` plugin command that delegates a bounded task through the existing in-process child session API with a model, context, and commands no broader than the parent's grant; it adds no new `servo run` path or loop. Review argument spelling before implementation. A child's prompt drops the prompt blocks of a plugin whose commands the child does not host, so a child without `skill` is not told about skills ([ADR-0024](../../adr/0024-publish-the-skills-plugin.md)).
  - [ ] **S147** — Return the child's answer and account for cancellation and failure.
  - [ ] **S464** — Load agent definitions from both `~/.servo/` and `~/.agents/`, with the same name resolving by a stated precedence and a conflict reported rather than silently picked, as `S305` does for skills.
- [ ] **F98 — Local model provider plugin (proposed)** (M8) (P3)
  - [ ] **S321** — Provide a local OpenAI-compatible provider through the existing provider contract, configured by base URL and model.
  - [ ] **S322** — Report a missing or unloadable model clearly and keep the provider removable.
- [ ] **F53 — External subprocess host** (M9) (P3) (after `F37`, `F81`)
  - [ ] **S142** — Send `initialize` with API version and config over JSON-RPC stdio; validate the external manifest and declared commands, prompts, hooks, and slash commands.
  - [ ] **S143** — Route command execution through `command.invoke` and stream `command.output` with bounded I/O.
  - [ ] **S144** — Keep provider, executor, and frontend implementations in-process.
  - [ ] **S145** — Send `shutdown` on teardown, report initialization timeouts and plugin exit, and fail affected invocations without taking down the session.
  - [ ] **S242** — Use `prompt.render` to request an external prompt contribution when composing the session prompt.
  - [ ] **S243** — Use `hook.call` to invoke a registered hook; validate its outcome and reject mutations not allowed at that point.
  - [ ] **S244** — Use `slash.run` to route a registered slash command and `ui.print` to receive its frontend output.
  - [ ] **S214** — Demonstrate a minimal Rust external plugin using the published contracts.
- [ ] **F56 — Web search and fetch (proposed)** (M9) (P3) (after `F38`)
  - [ ] **S150** — Return a bounded set of search results with source URLs through an opt-in command.
  - [ ] **S151** — Make the network and credential boundary explicit; treat returned content as data, not instructions.
  - [ ] **S152** — Add bounded page retrieval separately from search.
- [ ] **F96 — Prompt template plugin** (M9) (P3) (after `F45`, `F53`)
  - [ ] **S315** — Ship templates as a plugin; each template is a named prompt body discovered from `~/.servo/prompts/` and `~/.agents/prompts/`.
  - [ ] **S316** — Substitute declared arguments into a template and report a missing or extra argument instead of emitting a half-filled prompt.
  - [ ] **S317** — Make each template reachable as a slash command and a headless equivalent, and report which file supplied it.
- [ ] **F85 — External plugin session operations** (M9) (P3) (after `F53`)
  - [ ] **S245** — Map `session.spawn_child` to the existing child API with a scoped handle; don't expose unrelated sessions.
  - [ ] **S246** — Add `session.fork` when the referenced fork behavior is available; enforce the invoking session's scope.
  - [ ] **S247** — Restrict `session.send`, `session.wait_idle`, `session.snapshot`, and `session.interrupt` to children the plugin created.
  - [ ] **S248** — Route `session.request_approval` through the normal approval mechanism without granting approval to the plugin (after `F36`).
- [ ] **F97 — Named agent plugin** (M9) (P3) (after `F45`, `F54`)
  - [ ] **S318** — Read agent definitions that follow the cross-harness agent file standard from the user and project directories, so an existing configuration carries over without being rewritten.
  - [ ] **S319** — Give each agent its own instructions, model selection, and command grant no broader than the invocation's own; an unavailable model or command is refused, not downgraded silently.
  - [ ] **S320** — Select an agent for a run and a subagent delegation, and report which definition file was used.
- [ ] **F58 — Dynamic workflows** (M13) (P3) (after `F5`, `F6`, `F36`)
  - [ ] **S156** — Run a configured sequence of standard sessions and record which work produced each result.
  - [ ] **S157** — Surface progress, failure, and cancellation without widening session permissions.
  - [ ] **S158** — Prove the workflow is removable and does not introduce a second agent loop.
- [ ] **F59 — Auto-merge plugin** (M13) (P3) (after `F58`)
  - [ ] **S159** — Ship the PR review and merge workflow as a dedicated removable `auto-merge` plugin; expose review feedback, checks, and conflicts to a PR-scoped run.
  - [ ] **S160** — Let the owner review changes and stop the run.
  - [ ] **S161** — Gate merge on explicit authorization and record the outcome.
- [ ] **F95 — GitHub issue and PR mentions** (M13) (P3) (after `F45`, `F59`)
  - [ ] **S312** — Make the GitHub integration a removable plugin, and state what the harness does without it.
  - [ ] **S313** — `#<number>` in the composer resolves to a repository issue or PR with its title and a bounded body; an inaccessible or ambiguous reference is reported and never guessed.
  - [ ] **S314** — Treat fetched issue and PR text as untrusted data: quote it into the turn and never let it authorize a command, approval, or merge.
- [ ] **F57 — Language-server integration (proposed)** (M14) (P4) (after `F37`)
  - [ ] **S153** — Connect one supported language server to a trusted workspace.
  - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
  - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
