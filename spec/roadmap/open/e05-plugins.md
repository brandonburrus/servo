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
- [ ] **F183 — Agent Plugins** (M19) (P3) (after `F49`, `F50`, `F54`, `F184`) ([ADR-0103](../../adr/0103-packages-in-the-formats-of-other-agents.md), [spec](../../tech/agent-plugins.md))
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
- [ ] **F59 — Auto-merge plugin** (M14) (P3) (after `F95`) ([ADR-0122](../../adr/0122-servo-pushes-and-merges-for-the-owner.md), [spec](../../tech/auto-merge.md))
  - [ ] **S916** — Show the session's pull requests under the prompt field with their marks, and on `/auto-merge status [PR#]`, from a removable `auto_merge` plugin that only reads GitHub.
  - [ ] **S159** — Ship `/auto-merge`: the settings, the form that saves the owner's defaults, the words and numbers for one time, which of the session's pull requests it follows, and the offer of one opened later.
  - [ ] **S912** — Have the model prepare a pull request where there is none, and push and open it from outside the sandbox.
  - [ ] **S913** — Fix failed checks and conflicts in turns of the session, and push each fix from a repository of Servo's own.
  - [ ] **S160** — Let the owner review each fix with its cause, stop at any moment, and continue after a limit.
  - [ ] **S161** — Merge never or after a question, only the commit that the owner's yes covers, and record the outcome.
  - [ ] **S914** — Fix review comments from people who can write to the repository and from installed apps, and resolve or answer them as the owner set it.
  - [ ] **S917** — Merge by itself with `auto`, and ask after all where Servo resolved a person's comment, once `ask` has been used on real pull requests for a while.
  - [ ] **S915** — Offer the same to an app over `servo rpc`, once `F157` is there.
- [ ] **F95 — GitHub issue and PR mentions** (M14) (P3) (after `F45`, `F23`, `F124`) ([ADR-0099](../../adr/0099-github-references-resolve-through-gh.md), [spec](../../tech/github.md))
  - [x] **S312** — Make the GitHub integration a removable plugin, and state what the harness does without it.
  - [x] **S313** — Resolve composer `#<number>` references to issue or PR titles and bounded bodies without guessing, through `gh`, sending one that cannot be reached as typed with a warning.
  - [x] **S314** — Treat fetched issue and PR text as untrusted data that cannot authorize actions.
  - [ ] **S882** — Sign in to GitHub from an app with read-only access and no `gh`, keep the sign-in in the keychain, and use it before `gh` for everything the plugin reads. Offer the sign-in and the pull request of each branch to an app, once `F157` is there ([ADR-0110](../../adr/0110-servo-signs-in-to-github.md)).
  - [x] **S813** — Complete a typed `#<number>` from the repository's issues and PRs, open before closed, through `gh` cached in memory, without holding up the field, and put the kind and whether it is closed on each row.
- [ ] **F57 — Language-server integration (deferred)**
  - [ ] **S153** — Connect one supported language server to a trusted workspace.
  - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
  - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
- [ ] **F131 — Memory** (M19) (P4) (after `F166`, `F184`) ([ADR-0123](../../adr/0123-memory-is-the-owners-and-the-model-keeps-it.md), [spec](../../tech/memory.md))
  - [x] **S537** — Decide what memory across sessions needs beyond `AGENTS.md`, skills, and MCP servers.
  - [ ] **S920** — Give each plugin a folder in the Servo home that outlives a session and that no sandboxed command can read or write.
  - [ ] **S921** — Give plugins a memory store in the SDK. Save, show, search, list, and remove notes with the `memory` command, by project or with `--everywhere`. A save is refused past its limits, with a known secret, over a change that another session made, over the owner's own note, and from an agent, a run of an automation, or an untrusted project, and any use from a script (after `F166`, `S920`).
  - [ ] **S922** — Start a new session with one line for each note, at most 8 KiB, as a message that is not the owner's, once in a conversation. When not all fit, the owner's own and the ones read or changed last are listed (after `S851`, `S921`).
  - [ ] **S923** — Count saved, changed, and removed memories in the Transcript Rollup, and say what a lone one holds (after `S921`).
  - [ ] **S924** — Look through, edit, undo, move, mark, and remove notes in `/memory`, and with `servo memory` in a shell. When a project's folder is gone, offer its notes to the one that is open (after `S921`).
  - [ ] **S925** — Hold the model's changes for the owner, reflection's, or both, with `memory.approve`, and say on the attention line how many wait (after `S924`).
- [ ] **F194 — Reflection** (M20) (P4) (after `F58`, `F131`) ([ADR-0124](../../adr/0124-reflection-edits-memory-and-proposes-the-rest.md), [spec](../../tech/reflection.md))
  - [ ] **S926** — Let a plugin whose manifest says so read the project's finished sessions without command output, and ask a model that it names one question, with a structured answer and a cost limit. Mark in the log which parts of a message came from keystrokes, and what `/undo` took back.
  - [ ] **S927** — Reflect on one session from `/reflect`, where code checks each quote and command that the model names and settles what may become a memory unasked, and edit memory with what it finds, undoable in `/memory`. The next session says how many it changed (after `S925`, `S926`).
  - [ ] **S937** — Record which memories a session needed, and list the most needed ones first when not all fit, with room for important, new, and long unseen ones. `/memory` says why one is listed (after `S924`, `S927`).
  - [ ] **S933** — Find by code, before a model is asked, which kinds of context files a project uses, which of them lead to the same text, which are not to be changed, and which hold enough of the project's instructions to get new ones.
  - [ ] **S928** — Suggest changes to context files, skills, hooks, and permissions in `/reflect`, by the ordered list of kinds, and make one when the owner accepts it, uncommitted and with the project still trusted. One correction is enough, by the owner or the model itself. The same lesson is not suggested again for a place where the owner declined it. `reflection.changes` says which kinds are on. Hooks wait until a handler can be found on `PATH` and run in the session's sandbox (after `S927`, `S933`).
  - [ ] **S938** — Talk a suggestion over with a model in a session that `/reflect review` opens, the only one with a `reflect` command, which revises a suggestion and cannot accept or decline it (after `S928`).
  - [ ] **S929** — Find stale, doubled, and contradicted lines in the project's context files, with `/reflect files` (after `S928`, `S933`).
  - [ ] **S934** — Suggest a workflow when the owner directs several agents, or rounds of judging and fixing, by hand, without scripts, with limits, and checked before it is shown (after `F58`, `S928`).
  - [ ] **S935** — Suggest an agent definition when the owner keeps describing the same helper by hand, such as a reviewer, or a change to the definition that covers it (after `S928`).
  - [ ] **S936** — Suggest an update to a ticket or other item that an MCP server gave and the owner corrected, and make it in a session that can run only that server's command, which asks with the exact change before each call that is not read-only. Keep the names and read-only tags of each server's tools between sessions (after `S928`).
  - [ ] **S930** — Reflect in the background with `reflection.auto`, off by default and set with `/reflect auto [on|off]`, on sessions and context files, within `reflection.day_cost`, after naming the provider that gets the sessions. It is released only after `S932` (after `S929`).
  - [ ] **S931** — Watch an accepted change for 30 days, and suggest a stronger kind when the owner has to repeat themself (after `S928`).
  - [ ] **S932** — Measure false and missed lessons with evals on long sessions that hold hidden instructions, before `reflection.auto` is released.
- [ ] **F195 — User-level context files** (P3) ([ADR-0125](../../adr/0125-user-level-context-files.md), [spec](../../tech/extensions.md))
  - [ ] **S940** — Read `AGENTS.md` and `CONTEXT.md` from the Servo home as user-level context files, both loaded, before the workspace root's files, which win where they differ, under the same caps and deduplication.
- [ ] **F196 — Project `.mcp.json` interoperability** (P3) ([ADR-0127](../../adr/0127-project-mcp-json-interoperability.md), [spec](../../tech/mcp.md))
  - [ ] **S941** — Read the project root's `.mcp.json`, in Claude Code's format with its `${VAR}`, as the lowest MCP server source, skipping what Servo cannot run, under project trust, which it makes Servo ask for, and per-server approval, with Servo config overriding it and Servo never writing it, and write-protect it in the sandbox.
- [ ] **F197 — Agent help on first mention** (P3) ([spec](../../tech/agent-mentions.md))
  - [ ] **S942** — Preload the `agent start` help as a quiet harness message with the first agent-mention note in a conversation, and again only when it is no longer in context.
- [ ] **F198 — Remove `agent run`** (P2) ([ADR-0128](../../adr/0128-no-agent-run.md), [spec](../../tech/subagents.md))
  - [ ] **S943** — Remove `agent run` from the `agent` command, its summary, usage, help, and docs, and from the result delivery and permission paths; move the tests and e2e scenarios that used it to `agent start` and its results.
- [ ] **F175 — Goals (proposed)** (M20) (P4)
  - [ ] **S799** — Decide how a session keeps working until a condition the owner set is met: who judges it and on what evidence, how it waits for jobs and agents without spending, its default cap, and what a missing verdict, an interrupt, a compaction, and a restart do to it.
- [ ] **F176 — Loops (proposed)** (M20) (P4)
  - [ ] **S800** — Decide how a session repeats a prompt, at an interval or when the model chooses: how it ends, what bounds its spending and a conversation that grows with each round, what a restart does to it, and what it is for beside an automation that continues a session (`F100`).
