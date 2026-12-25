---
type: Roadmap
title: Servo roadmap
description: "The delivery index: every open feature, the milestones, and the file that holds each epic's features and slices."
tags: [spec, roadmap]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }
---

# Servo roadmap

This is the delivery index. The [PRD](PRD.md) owns outcomes and scope, the
[architecture](ARCHITECTURE.md) and [topic specs](tech/index.md) own contracts,
the [feature requirements](product/requirements.md) own acceptance criteria, and
the [ADRs](adr/index.md) record decisions.

## Find what you need

- **Work to pick up:** the [open features](#deliverables) table, then the one file
  its ID links to.
- **Where one ID is defined, open or delivered:** `grep -rnE '\*\*F49\b' spec/roadmap`.
  A feature's slices are the indented lines below it.
- **What closes a milestone:** [roadmap/milestones.md](roadmap/milestones.md).

Do not read `roadmap/delivered/` through: it is evidence for finished work, and the
[topic specs](tech/index.md) own how that work behaves.

## Update it

- **Finish a feature:** check its slices and its box, then move its whole block from
  `roadmap/open/` to the same file name under `roadmap/delivered/`. A partly
  finished feature stays whole in `open/`.
- **Add an item:** `task spec:roadmap` prints the next free IDs in this checkout.
  Other branches may already hold them, so check again after merging `main`.
- **After any edit under `roadmap/`:** run `task spec:roadmap`. It rewrites the three
  tables below from those files, so never edit a table by hand, and settle a merge
  conflict in one by running it. `task spec:validate` fails on a stale table.

## How to read this

- **Structure.** Deliverables are **Epic → Feature → Slice**, in one file per epic
  under `roadmap/open/` and `roadmap/delivered/`. A slice is checked when the
  checkout holds its evidence; a feature is checked when all its slices are, and an
  epic is complete when it has no open features.
- **Milestones** bundle features across epics, numbered in the order they are worked on. One closes when every feature
  under **Requires** is complete **and** every exit-gate item has evidence. The
  milestone after a feature's name is its primary home; a feature not named
  under **Requires** can land whenever its dependencies are ready.
- **Priority.** An open feature carries `(P1)` to `(P5)`: 1 is the immediate
  next work, 5 is nice-to-have. Dependencies (`after ...`) still set exact order
  and can pull a lower-priority enabler forward. Deferred items carry none.
- **Proposed** means scope or design is not committed. An unchecked item is not
  necessarily planned for the next milestone.
- **IDs.** `M`, `E`, `F`, and `S` IDs are unique within their type, not per
  parent. An item keeps its ID when it moves, and retired IDs are never reused:
  `S345` (folded into `S331`); `F63`, `F96`, `F99`, `S174`,
  `S315` to `S317`, and `S334` to `S336` (dropped); `F97` and `S318` (folded into
  `F54` and `S464`); `F69` (folded into `F66`); and `F30`, `F70`, `S83`, `S190`, `S191`, and `S249` to `S251` (covered by `F136`). `S456`, `S457`, `S465`, and
  `S466` were each issued to two slices; the later slice of each pair was renumbered
  `S469`, `S470`, `S471`, and `S472`. `S478` was also issued twice, and the MCP
  elicitation slice is now `S510`. So was `S477`: the code-review re-verification slice is
  now `S504`. The code-review slices first given `S478` to `S482` are `S505` to `S509`. Milestones are the
  exception: they are renumbered to follow priority, last on 2026-12-24
  ([mapping](log.md)). A milestone number in an ADR or an older log entry refers to the
  plan as it stood then.
- **Slices** name the command, key, protocol method, event, or visible action
  delivered, with the arguments that change behavior and the exit or refusal
  conditions. Proposed work describes the operation without committing to a
  spelling or wire format. Whether an operation ships as a CLI verb, a slash
  command, or both is a [surface contract](tech/surfaces.md#command-structure).
- [Deferred](#deferred) records owner decisions not to build something yet; it
  is not a backlog.

## Milestones

The `Requires` lists and exit gates are in [roadmap/milestones.md](roadmap/milestones.md).

<!-- generated:milestones -->
| ID | Milestone | Status | Required features still open |
|---|---|---|---|
| M1 | Terminal MVP | delivered | none |
| M2 | Measurable runs | delivered | none |
| M3 | Trusted core | delivered | none |
| M4 | Context and instructions | delivered | none |
| M5 | Turn control and recovery | delivered | none |
| M6 | Budgets and diagnostics | delivered | none |
| M7 | Subagents | delivered | none |
| M8 | Permissions | open | `F38` |
| M9 | Detached sessions | open | `F136`, `F139`, `F154` |
| M10 | Agent visibility | open | `F125` |
| M11 | Providers | open | `F9`, `F94`, `F103`, `F124`, `F126`, `F127` |
| M12 | Session management | open | `F8`, `F23`, `F26`, `F34`, `F93`, `F128`, `F135` |
| M13 | Hardening and release | open | `F61`, `F62`, `F64`, `F75`, `F76`, `F129` |
| M14 | Mac app | open | `F66`, `F67`, `F86`, `F157`, `F158` |
| M15 | Automations | open | `F100` |
| M16 | Web interface | open | `F71` |
| M17 | Canvases | open | `F68`, `F164`, `F165`, `F166` |
| M18 | Linux app | open | `F160`, `F167` |
| M19 | Plugin RPC and clients | open | `F53`, `F73`, `F80`, `F82`, `F83`, `F85` |
| M20 | Workflows and review | open | `F56`, `F58`, `F59`, `F95` |
| M21 | Platforms | open | `F39`, `F40`, `F130` |
<!-- /generated:milestones -->

## Deliverables

Every open feature, by priority, with deferred ones last:

<!-- generated:open -->
| ID | Feature | Priority | Milestone | After |
|---|---|---|---|---|
| [F38](roadmap/open/e04-execution.md) | Command permissions | P1 | M8 | `F36`, `F37` |
| [F136](roadmap/open/e01-core.md) | Detached sessions | P1 | M9 | `F65`, `F38`, `F91`, `F154` |
| [F139](roadmap/open/e03-tui.md) | Sessions screen | P1 | M9 | `F136` |
| [F154](roadmap/open/e03-tui.md) | Notifications | P1 | M9 | `F54` |
| [F125](roadmap/open/e03-tui.md) | Agent visibility | P1 | M10 | `F54`, `F136` |
| [F169](roadmap/open/e02-cli.md) | Start and resume options | P1 | M12 |  |
| [F9](roadmap/open/e01-core.md) | Alternate providers | P2 | M11 | `S129` |
| [F94](roadmap/open/e03-tui.md) | Session preferences | P2 | M11 | `F87`, `F92` |
| [F98](roadmap/open/e05-plugins.md) | Local model provider plugin (proposed) | P2 | M11 |  |
| [F103](roadmap/open/e02-cli.md) | Provider management | P2 | M11 | `F13`, `F89`, `F9`, `F126` |
| [F124](roadmap/open/e04-execution.md) | Model-decided permissions | P2 | M11 | `F38` |
| [F126](roadmap/open/e01-core.md) | Model and capability discovery | P2 | M11 | `F112`, `F9` |
| [F127](roadmap/open/e01-core.md) | Backup model | P2 | M11 | `F103` |
| [F8](roadmap/open/e01-core.md) | Forked workspace isolation | P2 | M12 | `F7`, `F101` |
| [F23](roadmap/open/e02-cli.md) | Session library | P2 | M12 | `F19`, `F37`, `F139` |
| [F26](roadmap/open/e03-tui.md) | Interactive inspection and controls | P2 | M12 |  |
| [F34](roadmap/open/e04-execution.md) | Named shells | P2 | M12 | `F31` |
| [F93](roadmap/open/e03-tui.md) | Keybindings | P2 | M12 |  |
| [F128](roadmap/open/e03-tui.md) | Voice input | P2 | M12 |  |
| [F135](roadmap/open/e02-cli.md) | Storage and memory limits | P2 | M12 |  |
| [F170](roadmap/open/e02-cli.md) | Administration from the shell | P2 | M12 |  |
| [F172](roadmap/open/e02-cli.md) | Further start options | P2 | M12 | `F169` |
| [F61](roadmap/open/e06-evals.md) | Acceptance and transport coverage | P2 | M13 |  |
| [F62](roadmap/open/e06-evals.md) | Harbor benchmark and baseline | P2 | M13 | `F18` |
| [F64](roadmap/open/e06-evals.md) | Performance evidence | P2 | M13 |  |
| [F75](roadmap/open/e10-release.md) | Distribution and first run | P2 | M13 |  |
| [F76](roadmap/open/e10-release.md) | Self-update | P2 | M13 | `F75`, `F136` |
| [F129](roadmap/open/e04-execution.md) | Security hardening | P2 | M13 | `F38`, `F54`, `F9` |
| [F133](roadmap/open/e06-evals.md) | Permission reviewer measurement | P2 | M13 | `F62`, `F124` |
| [F166](roadmap/open/e04-execution.md) | Local servers in the sandbox | P2 | M17 |  |
| [F155](roadmap/open/e03-tui.md) | Configurable title and status rows | P3 | M12 |  |
| [F171](roadmap/open/e02-cli.md) | Shell completions | P3 | M12 | `F169`, `F170` |
| [F174](roadmap/open/e02-cli.md) | Hooks outside a session | P3 | M12 | `F170` |
| [F173](roadmap/open/e10-release.md) | Uninstall | P3 | M13 | `F76` |
| [F66](roadmap/open/e07-desktop.md) | Mac app | P3 | M14 | `F157`, `F139`, `F125`, `F75` |
| [F67](roadmap/open/e07-desktop.md) | Visual session inspector | P3 | M14 | `F22`, `F66` |
| [F86](roadmap/open/e02-cli.md) | Surface entry points | P3 | M14 | `F46`, `F66` |
| [F157](roadmap/open/e02-cli.md) | `servo rpc` | P3 | M14 | `F136`, `F139` |
| [F158](roadmap/open/e07-desktop.md) | Mac integrations | P3 | M14 | `F66` |
| [F100](roadmap/open/e02-cli.md) | Local automations | P3 | M15 | `F136`, `F91`, `F38` |
| [F137](roadmap/open/e01-core.md) | Attach over SSH (proposed) | P3 | M15 | `F136` |
| [F71](roadmap/open/e08-web.md) | Browser surface | P3 | M16 | `F157`, `F36` |
| [F115](roadmap/open/e03-tui.md) | Diff review (proposed) | P3 | M16 | `F125` |
| [F162](roadmap/open/e08-web.md) | Passkey sign-in | P3 | M16 | `F71` |
| [F163](roadmap/open/e08-web.md) | Web changes and agents | P3 | M16 | `F71`, `F125`, `F100` |
| [F68](roadmap/open/e07-desktop.md) | Canvases and pages | P3 | M17 | `F66`, `F71` |
| [F164](roadmap/open/e07-desktop.md) | Browser canvas | P3 | M17 | `F68`, `F166` |
| [F165](roadmap/open/e07-desktop.md) | Panels | P3 | M17 | `F68` |
| [F160](roadmap/open/e07-desktop.md) | Linux app | P3 | M18 | `F71`, `F163`, `F165`, `F76` |
| [F167](roadmap/open/e07-desktop.md) | Browser canvas on Linux | P3 | M18 | `F160`, `F164` |
| [F53](roadmap/open/e05-plugins.md) | External subprocess host | P3 | M19 | `F37`, `F81` |
| [F73](roadmap/open/e09-editor.md) | Agent Client Protocol adapter | P3 | M19 | `F4` |
| [F80](roadmap/open/e11-sdk.md) | Version compatibility | P3 | M19 |  |
| [F82](roadmap/open/e11-sdk.md) | Python SDK | P3 | M19 | `F81`, `F53`, `F80` |
| [F83](roadmap/open/e11-sdk.md) | TypeScript SDK | P3 | M19 | `F82` |
| [F85](roadmap/open/e05-plugins.md) | External plugin session operations | P3 | M19 | `F53` |
| [F56](roadmap/open/e05-plugins.md) | Web search and fetch (proposed) | P3 | M20 | `F38` |
| [F58](roadmap/open/e05-plugins.md) | Dynamic workflows | P3 | M20 | `F5`, `F6`, `F36` |
| [F59](roadmap/open/e05-plugins.md) | Auto-merge plugin | P3 | M20 | `F58` |
| [F95](roadmap/open/e05-plugins.md) | GitHub issue and PR mentions | P3 | M20 | `F45`, `F59` |
| [F131](roadmap/open/e05-plugins.md) | Cross-session memory (proposed) | P4 | M19 |  |
| [F132](roadmap/open/e01-core.md) | Programmatic tool calling (proposed) | P4 | M19 |  |
| [F39](roadmap/open/e04-execution.md) | Linux containment | P5 | M21 | `F31`, `S129` |
| [F40](roadmap/open/e04-execution.md) | Container execution | P5 | M21 | `F31`, `S129` |
| [F41](roadmap/open/e04-execution.md) | Native Windows runtime | P5 | M21 |  |
| [F120](roadmap/open/e10-release.md) | Native Windows distribution | P5 | M21 | `F41`, `F75` |
| [F130](roadmap/open/e01-core.md) | Bedrock and Vertex sign-in | P5 | M21 | `F9` |
| [F138](roadmap/open/e01-core.md) | Cloud sessions (proposed) | P5 | M21 | `F137` |
| [F161](roadmap/open/e07-desktop.md) | Windows app | P5 | M21 | `F160`, `F41` |
| [F57](roadmap/open/e05-plugins.md) | Language-server integration (deferred) |  |  |  |
| [F116](roadmap/open/e03-tui.md) | Plan mode (deferred) |  |  |  |
| [F134](roadmap/open/e04-execution.md) | Interactive programs (deferred) |  |  |  |
| [F156](roadmap/open/e10-release.md) | GitHub Action |  |  | `F75`, `F91` |
<!-- /generated:open -->

Each count links to the file that holds those features:

<!-- generated:epics -->
| ID | Epic | Open features | Delivered features |
|---|---|---|---|
| E1 | Core Agent Harness | [9](roadmap/open/e01-core.md) | [25](roadmap/delivered/e01-core.md) |
| E2 | CLI | [11](roadmap/open/e02-cli.md) | [13](roadmap/delivered/e02-cli.md) |
| E3 | TUI | [10](roadmap/open/e03-tui.md) | [16](roadmap/delivered/e03-tui.md) |
| E4 | Execution Engine | [9](roadmap/open/e04-execution.md) | [6](roadmap/delivered/e04-execution.md) |
| E5 | Plugin Runtime | [9](roadmap/open/e05-plugins.md) | [14](roadmap/delivered/e05-plugins.md) |
| E6 | Evaluation Harness | [4](roadmap/open/e06-evals.md) | [1](roadmap/delivered/e06-evals.md) |
| E7 | Desktop App | [9](roadmap/open/e07-desktop.md) | [1](roadmap/delivered/e07-desktop.md) |
| E8 | Web Interface | [3](roadmap/open/e08-web.md) | 0 |
| E9 | Editor Interface | [1](roadmap/open/e09-editor.md) | 0 |
| E10 | Release Tooling | [5](roadmap/open/e10-release.md) | [4](roadmap/delivered/e10-release.md) |
| E11 | Plugin SDK | [3](roadmap/open/e11-sdk.md) | [3](roadmap/delivered/e11-sdk.md) |
| E12 | Code review remediation | 0 | [1](roadmap/delivered/e12-code-review.md) |
<!-- /generated:epics -->

## Deferred

Recorded here so these do not get re-proposed as new scope. Each needs an owner
decision before it becomes a feature.

- **Spend limits and automatic compaction.** Deferred out of the daily-driver gate
  into the `budgeting` and compaction plugins (`F12` in `M6`, `F11` in `M4`). Core
  keeps no default cap and never compacts on its own; re-propose only as a plugin
  change. Automatic compaction is off by default on purpose: the model manages its own
  context.
- **Plan and execute mode.** A no-write planning phase before execution is parked
  (`F116`). `S82` keeps the evaluation open; nothing may be built on it first.
- **Model-managed task tracking.** A todo/task list the model updates is not
  committed. Long sessions show models stop maintaining such a list, so a design
  is needed before it is specced.
- **Notebook (`.ipynb`) input.** `S276` covers PDF only; notebooks wait for a
  concrete use case.
- **Interactive provider login.** `F13` stores credentials and redacts secrets
  instead. A browser OAuth flow for a provider may be added later; MCP OAuth
  (`S307`) is the exception because the server requires it.
- **Interactive programs.** Typing into a running program (`F134`) is parked. Named shells
  (`F34`) keep only a folder and exported variables.
- **Language servers.** Diagnostics and definition lookup (`F57`) are parked.
- **Project instruction bootstrap (`/init`).** Dropped. Good public skills already cover
  that kind of workflow.
- **Prompt templates.** Dropped. A skill already gives a person `/<name>` with arguments.
- **Installing skills.** Dropped. `npx skills` installs into `.agents/skills`, which Servo reads.
- **File-editing tools.** The model gets no dedicated tool or command for editing files.
  Everything it does goes through `bash` commands, or possibly programmatic tool calling
  (`F132`) later.
- **FreeHand comparison.** Dropped. The benchmark compares Servo with its own recorded
  baseline (`S173`).
- **Provider model variants.** A `#variant` model suffix is not adopted. One
  reasoning level per turn (`F87`) carries this intent; a provider-specific
  preset list is not planned.
- **A Mac App Store version.** Dropped. Apple's sandbox would keep the app, and a `servo` inside it, from
  running the owner's tools in the owner's folders ([ADR-0082](adr/0082-native-mac-app-over-servo-rpc.md)).
- **More from the GitHub Action.** The action (`F156`) runs a task and has no priority yet. A built-in
  pull request review is parked, and so are answering `@servo` in comments and a repository of its
  own for GitHub's Marketplace. The owner wants the last one later.
- **Feedback upload.** Not scheduled. `F90` covers
  diagnostics only.
- **Standing goals.** A `/goal`-style objective that keeps working across turns
  is deferred. It needs the same execution model as self-waking loops, and a
  long-lived objective is not yet distinguishable from an automation (`F100`).
- **Webhooks for automations.** Parked. Schedules and checks (`F100`) cover most of it without anything that listens for a
  call from outside. A tunnel of the owner's own is the likely form.
- **Self-waking loops.** A `/loop`-style command that re-runs a prompt on a timer
  from inside a turn is deferred. `F100` is the current answer for scheduled
  work; revisit only after its ADR settles the execution model.
- **Sibling-agent messaging.** Agents talking to each other outside a
  parent/child edge is deferred. `F54` deliberately stays one-directional.
- **Telling the model its remaining budget.** A reminder in the transcript or on a
  tool result is not wanted, by owner decision on 2026-12-18: budgets are the
  user's concern, not the model's. The `budgeting` plugin never writes to what the
  model reads; re-propose only with a new owner decision.

## Boundaries

The [product exclusions and revisit triggers](PRD.md#out-of-scope)
still apply. This plan does not promise a swappable loop, a daemon, interactive
programs inside bash, weaker-model tuning, a marketplace, Homebrew distribution,
or WASM plugins. Unassigned items are real deliverables or explicit proposals,
not gates for unrelated milestones.
