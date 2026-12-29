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
- [ ] **F56 — Web search and fetch** (M20) (P3) (after `F38`) ([ADR-0129](../../adr/0129-search-starts-as-a-trial-and-halts-at-its-limit.md), [spec](../../tech/web-search.md))
  - [ ] **S150** — Return a bounded set of search results with source URLs through `search`, with keyless Exa as a trial that the owner agrees to before the first query is sent.
  - [x] **S1010** — Return a bounded set of results through `search` from Tavily, whose key the first search asks for in a masked field, checks, and keeps in the keychain. The owner can say no, which stops search for the session.
  - [x] **S151** — Hold `search` to its network and credential boundary: one host, no redirects, no query with a known secret, a user-only config, and results marked as data.
  - [ ] **S950** — Halt the session when the trial's limit is reached, until the owner sets up a service or continues without search, which the model is told as an error (after `S150`, `S1010`).
  - [x] **S951** — Search through `exa` and `firecrawl` with the owner's key (after `S1010`).
  - [x] **S952** — Search through the owner's own server with `searxng` (after `S1010`).
  - [ ] **S953** — Ask Exa for its keyless limit and for written permission, repeat the limit's test from a second network, and settle whether the trial takes filters (before `S150`).
  - [ ] **S954** — Halt an agent whose search reaches the limit, and ask through the top session, with one answer for all of its agents (after `S950`).
  - [x] **S152** — Read one public page with [`fetch`](../../tech/web-pages.md) as bounded Markdown, without a key. An address that the owner typed or a search found needs no permission check ([ADR-0152](../../adr/0152-an-address-the-owner-gave-is-opened-without-a-check.md)), and a page that needs a browser comes through the owner's search service.
- [ ] **F85 — External plugin session operations (deferred)** (after `F53`)
  - [ ] **S245** — Map `session.spawn_child` to the existing child API with a scoped handle; don't expose unrelated sessions.
  - [ ] **S246** — Add `session.fork` when the referenced fork behavior is available; enforce the invoking session's scope.
  - [ ] **S247** — Restrict `session.send`, `session.wait_idle`, `session.snapshot`, and `session.interrupt` to children the plugin created.
  - [ ] **S248** — Route `session.request_approval` through the normal approval mechanism without granting approval to the plugin (after `F36`).
- [ ] **F58 — Workflows** (M20) (P3) (after `F5`, `F6`, `F36`, `F54`, `F38`) ([ADR-0098](../../adr/0098-a-workflow-is-a-folder-that-servo-runs.md), [spec](../../tech/workflows.md))
  - [x] **S802** — Read a workflow folder and check all of it, with `workflow list|check|guide`, `servo workflow ls|show|check`, the prompt block, and trust by name.
  - [x] **S156** — Run agent and command steps in order, in parallel, for each entry, and if a condition holds, one run at a time in a session, with every start and end in the log.
  - [x] **S810** — Ask the owner before the model starts a workflow, in every permission mode, until an `allow` entry for `workflow start` turns it off.
  - [x] **S803** — Hand typed results on with `workflow finish`, a fixed choice among them, checked when the agent runs it, and insert them as data in a task and as one argument in a command.
  - [x] **S985** — Repeat a step several times, in parallel too, decide over many results, keep only some entries, stop early, and go on after a failure with `retry`.
  - [x] **S986** — Ask for missing inputs of `/<name>` in a form, and complete input names and values.
  - [x] **S1001** — Bring the session the state of the run with each message of the owner, small and without text that a step wrote.
  - [x] **S966** — Draw a run or a workflow as a diagram on `/workflows` and with `/workflows visualize`, from left to right, scrolling both ways, and above the line of a start.
  - [ ] **S804** — Repeat a group until a condition holds, with a new agent each round or the same one, and ask the owner with a step.
  - [ ] **S805** — Grow a group from what a `next` command answers, with the `servo_workflow` helper for Python.
  - [ ] **S806** — Run sub-workflows, and agents, skills, and workflows from outside the folder, to the depth of three.
  - [ ] **S807** — Prepare a workflow with `setup` once for each content and Servo version, at the first start or ahead of it with `servo workflow setup`.
  - [ ] **S157** — Tell the coordinator what failed, and let it redo, give, or skip a step, change what has not started, save, and stop, without widening session permissions.
  - [ ] **S812** — Tell the coordinator how a run is going after every so many steps, from `progress` in the file or `workflow progress`, and not at all without one.
  - [ ] **S808** — Go on after a restart with `workflow resume`, with finished steps kept.
  - [ ] **S809** — Show the current run and every workflow to the owner on `/workflows`, start one with `/<name>` and `servo run --workflow`, keep past runs with their results, and print the graph as JSON.
  - [ ] **S811** — Start a workflow from an automation that names it, without a model (after `F100`).
  - [x] **S158** — Prove the workflow is removable and does not introduce a second agent loop.
- [ ] **F59 — Auto-merge plugin** (M14) (P3) (after `F95`) ([ADR-0147](../../adr/0147-the-model-looks-after-its-pull-request.md), [spec](../../tech/auto-merge.md))
  - [x] **S916** — Show the session's pull requests under the prompt field with their marks, and on `/auto-merge status [PR#]`, from a removable `auto_merge` plugin.
  - [x] **S159** — Ship `/auto-merge`: the settings, the form that saves the owner's defaults, the words and numbers for one time, which of the session's pull requests it follows, and the offer of one opened later.
  - [x] **S912** — Have the model prepare a pull request where there is none, and push and open it from outside the sandbox.
  - [x] **S913** — Fix failed checks and conflicts in turns of the session, and push each fix from a repository of Servo's own.
  - [x] **S160** — Let the owner review each fix with its cause, stop at any moment, and continue after a limit.
  - [x] **S161** — Merge never or after a question, only the commit that the owner's yes covers, and record the outcome.
  - [x] **S914** — Fix review comments from people who can write to the repository and from installed apps, and resolve or answer them as the owner set it.
  - [x] **S917** — Merge by itself with `auto`, and ask after all where Servo resolved a person's comment.
  - [x] **S1000** — Hand over each failed check and comment while other checks still run, hold the commits until all are done, wake the model to push them, and count the checks that are done beside each pull request under the prompt field.
  - [x] **S1002** — Tell the model to merge the base branch when the branch is out of date, along with a fix where there is one, so that one push covers both.
  - [x] **S1003** — Have the model push, reply, resolve, and run a flaky check again with commands that work in every turn, and wake it once for each new thing, without judging its turns.
  - [ ] **S915** — Offer the same to an app over `servo rpc`, once `F157` is there.
  - [x] **S993** — Open, answer, update, merge, and push with Servo's sign-in where it reaches the repository, without `gh` or a Git login ([ADR-0144](../../adr/0144-servos-sign-in-can-write.md)).
  - [x] **S994** — Sign in and out of GitHub from the terminal and a shell, and offer it where auto-merge needs a login ([ADR-0144](../../adr/0144-servos-sign-in-can-write.md)).
- [ ] **F95 — GitHub issue and PR mentions** (M14) (P3) (after `F45`, `F23`, `F124`) ([ADR-0099](../../adr/0099-github-references-resolve-through-gh.md), [spec](../../tech/github.md))
  - [x] **S312** — Make the GitHub integration a removable plugin, and state what the harness does without it.
  - [x] **S313** — Resolve composer `#<number>` references to issue or PR titles and bounded bodies without guessing, through `gh`, sending one that cannot be reached as typed with a warning.
  - [x] **S314** — Treat fetched issue and PR text as untrusted data that cannot authorize actions.
  - [x] **S882** — Sign in to GitHub from an app without `gh`, keep the sign-in in the keychain, and use it before `gh` for everything the plugin reads. Offer the sign-in and the pull request of each branch to an app, once `F157` is there ([ADR-0110](../../adr/0110-servo-signs-in-to-github.md)).
  - [ ] **S977** — Read the open pull requests of a repository, and one with its checks, reviews, comments, and files, for an app, and write nothing ([spec](../../tech/github.md#one-pull-request)).
  - [x] **S813** — Complete a typed `#<number>` from the repository's issues and PRs, open before closed, through `gh` cached in memory, without holding up the field, and put the kind and whether it is closed on each row.
- [ ] **F57 — Language-server integration (deferred)**
  - [ ] **S153** — Connect one supported language server to a trusted workspace.
  - [ ] **S154** — Expose read-only diagnostics and definition lookup as discoverable commands.
  - [ ] **S155** — Shut down the server with the session and report missing or incompatible servers.
- [ ] **F194 — Reflection** (M20) (P4) (after `F58`, `F131`) ([ADR-0124](../../adr/0124-reflection-edits-memory-and-proposes-the-rest.md), [spec](../../tech/reflection.md))
  - [ ] **S926** — Let a plugin whose manifest says so read the project's finished sessions without command output, and ask a model that it names one question, with a structured answer and a cost limit. Mark in the log which parts of a message came from keystrokes or Servo's voice input, and what `/undo` took back.
  - [ ] **S927** — Reflect on one session from `/reflect`, where code checks each quote and command that the model names and settles what may become a memory unasked, and edit memory with what it finds, undoable in `/memory`. It does so through a memory store in the SDK, and `memory.approve` takes `reflection` and `both`. A lesson from commands that may weaken security waits (after `S925`, `S926`).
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
- [ ] **F176 — Loops (deferred)** (M20) (P4)
  - [ ] **S800** — Parked by the owner on 2026-12-28, until a use turns up that nothing else covers. Looking at something again after a while is `wake --in` (`F206`), work that comes back every day is an automation (`F100`), and work that goes on until it is done is a goal (`F175`). What would be left is repeating a prompt in one conversation, which grows with each round.
