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
- [ ] **F184 — Hooks that steer the model** (M19) (P3) (after `F51`) ([ADR-0102](../../adr/0102-hooks-that-steer-the-model.md), [spec](../../tech/plugin-system.md#hooks))
  - [ ] **S851** — Let a configured handler for `session_start`, `user_message`, and `tool_after` return `context`, a text of at most 16 KiB that the model reads as that hook's, recorded as `hook.context`, so that a resume sends the same conversation. A handler that fails adds nothing, and a blocked prompt drops the text with it.
  - [ ] **S852** — Fire `pre_turn_end` when the model has finished its answer, where a block keeps the main session's turn going with its reason, at most five times in a turn. The sixth ends it with the warning `hook_continue_limit`. It does not fire for a turn that was interrupted, failed, or was stopped, and an interrupt or a message from the owner always goes first.
  - [ ] **S853** — Give `tool_after` the call's `tool_input`, as `tool_before` has it, so that a handler knows which command its output came from.
- [ ] **F183 — Plugin packages** (M19) (P3) (after `F49`, `F50`, `F54`, `F184`) ([ADR-0103](../../adr/0103-packages-in-the-formats-of-other-agents.md), [spec](../../tech/plugin-packages.md))
  - [ ] **S842** — Install, list, and remove packages in the Agent Plugins format and in Claude Code's with `servo plugin add <source> [<name>]`, `ls`, and `rm`, from a git repository, a branch, a tag, a whole commit SHA, a folder, or a plugin list, after an approval that shows what runs and what is skipped. A changed copy is off until it is approved again.
  - [ ] **S843** — Load a package's skills, agents, and MCP servers under its name, with the variables that the owner granted and no others.
  - [ ] **S844** — Run a package's hooks by the rules of its format, where they can refuse and never approve, and name at approval the ones that can never fire.
  - [ ] **S845** — Load a package's commands as `/<package>:<command>`, with their arguments filled in. Only packages have commands.
  - [ ] **S846** — Install, update, and remove packages in a session with `/plugin add`, `update`, and `rm`, applied when no turn runs (after `S842`).
  - [ ] **S847** — Update packages with `servo plugin update [<name>] [--latest]`, and by themselves with `packages.auto_update`, off by default, once a version has been known for `packages.min_age_days`. One that changes what runs waits for the owner.
- [ ] **F56 — Web search and fetch (proposed)** (M20) (P3) (after `F38`)
  - [ ] **S150** — Return a bounded set of search results with source URLs through an opt-in command.
  - [ ] **S151** — Make the network and credential boundary explicit; treat returned content as data, not instructions.
  - [ ] **S152** — Add bounded page retrieval separately from search.
- [ ] **F85 — External plugin session operations (deferred)** (after `F53`)
  - [ ] **S245** — Map `session.spawn_child` to the existing child API with a scoped handle; don't expose unrelated sessions.
  - [ ] **S246** — Add `session.fork` when the referenced fork behavior is available; enforce the invoking session's scope.
  - [ ] **S247** — Restrict `session.send`, `session.wait_idle`, `session.snapshot`, and `session.interrupt` to children the plugin created.
  - [ ] **S248** — Route `session.request_approval` through the normal approval mechanism without granting approval to the plugin (after `F36`).
- [ ] **F58 — Dynamic workflows** (M20) (P3) (after `F5`, `F6`, `F36`, `F54`, `F38`) ([ADR-0098](../../adr/0098-a-workflow-is-a-folder-that-servo-runs.md), [spec](../../tech/workflows.md))
  - [ ] **S802** — Read a workflow folder and check all of it, with `workflow list|check|guide`, `servo workflow ls|show|check`, the prompt block, and trust that covers every file in it.
  - [ ] **S156** — Run agent and command steps in order, together, for each entry, and only if a condition holds, one run at a time in a session, with every start and end in the log.
  - [ ] **S810** — Ask the owner before the model starts a workflow, in every permission mode, until an `allow` entry for `workflow start` turns it off.
  - [ ] **S803** — Hand typed results on with `workflow finish`, a fixed choice among them, checked when the agent runs it, and insert them as data in a task and as one argument in a command.
  - [ ] **S804** — Repeat a group until a condition holds, with a new agent each round or the same one, and ask the owner with a step.
  - [ ] **S805** — Grow a group from what a `next` command answers, with the `servo_workflow` helper for Python.
  - [ ] **S806** — Run sub-workflows, and agents, skills, and workflows from outside the folder, to the depth of three.
  - [ ] **S807** — Prepare a workflow with `setup` once for each content and Servo version, at the first start or ahead of it with `servo workflow setup`.
  - [ ] **S157** — Tell the coordinator what failed, and let it redo, give, or skip a step, change what has not started, save, and stop, without widening session permissions.
  - [ ] **S812** — Tell the coordinator how a run is going after every so many steps, from `progress` in the file or `workflow progress`, and not at all without one.
  - [ ] **S808** — Go on after a restart with `workflow resume`, with finished steps kept.
  - [ ] **S809** — Show the current run and every workflow to the owner on `/workflows`, start one with `/<name>` and `servo run --workflow`, keep past runs with their results, and print the graph as JSON.
  - [ ] **S811** — Start a workflow from an automation that names it, without a model (after `F100`).
  - [ ] **S158** — Prove the workflow is removable and does not introduce a second agent loop.
- [ ] **F59 — Auto-merge plugin** (M20) (P3) (after `F58`, `F95`)
  - [ ] **S159** — Ship the PR review and merge workflow as a removable `auto-merge` plugin with scoped feedback access.
  - [ ] **S160** — Let the owner review changes and stop the run.
  - [ ] **S161** — Gate merge on explicit authorization and record the outcome.
- [ ] **F95 — GitHub issue and PR mentions** (M20) (P3) (after `F45`, `F23`, `F124`) ([ADR-0099](../../adr/0099-github-references-resolve-through-gh.md), [spec](../../tech/github.md))
  - [ ] **S312** — Make the GitHub integration a removable plugin, and state what the harness does without it.
  - [ ] **S313** — Resolve composer `#<number>` references to issue or PR titles and bounded bodies without guessing, through `gh`, sending one that cannot be reached as typed with a warning.
  - [ ] **S314** — Treat fetched issue and PR text as untrusted data that cannot authorize actions.
  - [ ] **S882** — Sign in to GitHub from an app with read-only access and no `gh`, keep the sign-in in the keychain, and use it before `gh` for everything the plugin reads ([ADR-0110](../../adr/0110-servo-signs-in-to-github.md)).
  - [ ] **S813** — Complete a typed `#<number>` from the repository's issues and PRs, open before closed, through `gh` cached in memory, without holding up the field, and put the kind and whether it is closed on each row.
- [ ] **F178 — Agent mentions** (M12) (P3) (after `F54`, `S229`) ([spec](../../tech/agent-mentions.md))
  - [ ] **S815** — Send a line that starts with an `@agent` mention, and names no other agent, straight to that agent with `direct`, starting one when none is running, record it as `agent.directed`, and tell the main session, with the owner's words from `/agents` as a `user` message too.
  - [ ] **S816** — Send any other line that mentions agents to the main session, with a note that names each one and what is running.
  - [ ] **S817** — Offer agents beside files in the list `@` opens, and show in the field where the line will go before it is sent, after the owner has reviewed a mock.
- [ ] **F57 — Language-server integration (deferred)**
  - [ ] **S153** — Connect one supported language server to a trusted workspace.
  - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
  - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
- [ ] **F131 — Cross-session memory (proposed)** (M19) (P4)
  - [ ] **S537** — Decide what memory across sessions needs beyond `AGENTS.md`, skills, and MCP servers.
- [ ] **F177 — Trust covers whole skills** (M13) (P3) (after `F37`, `F49`) ([ADR-0105](../../adr/0105-trust-covers-whole-skills.md), [spec](../../tech/config.md#configuration))
  - [ ] **S801** — Include every file of a skill in a `skills` folder in the content that trust covers, and the files in `scripts/`, `references/`, and `assets/` beside any other `SKILL.md`, but for `.DS_Store`, `__pycache__`, and `node_modules`, so that changing one asks for trust again, as changing `SKILL.md` does.
- [ ] **F175 — Goals (proposed)** (M20) (P4)
  - [ ] **S799** — Decide how a session keeps working until a condition the owner set is met: who judges it and on what evidence, how it waits for jobs and agents without spending, its default cap, and what a missing verdict, an interrupt, a compaction, and a restart do to it.
- [ ] **F176 — Loops (proposed)** (M20) (P4)
  - [ ] **S800** — Decide how a session repeats a prompt, at an interval or when the model chooses: how it ends, what bounds its spending and a conversation that grows with each round, what a restart does to it, and what it is for beside an automation that continues a session (`F100`).
