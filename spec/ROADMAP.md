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
- **Milestones** bundle features across epics. One closes when every feature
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
  `S345` (folded into `S331`), `M11`, and `M12`. `S456`, `S457`, `S465`, and
  `S466` were each issued to two slices; the later slice of each pair was renumbered
  `S469`, `S470`, `S471`, and `S472`. `S478` was also issued twice, and the MCP
  elicitation slice is now `S510`. Milestone numbers in historical ADRs refer to
  the plan as it stood then; [`adr/index.md`](adr/index.md) maps them onto this one.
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
| M4 | Context and instructions (proposed) | open | `F99` |
| M5 | Configuration, distribution, and performance (proposed) | open | `F64`, `F75` |
| M6 | Turn control and recovery (proposed) | open | none |
| M7 | Delegation and fork isolation (proposed) | open | `F8`, `F54` |
| M8 | Providers and inputs (proposed) | open | `F9`, `F94`, `F103` |
| M9 | Extensions and policy (proposed) | open | `F53`, `F85`, `F96`, `F97` |
| M10 | Session operations and controls (proposed) | open | `F23`, `F26`, `F34`, `F76` |
| M13 | Automation and review (proposed) | open | `F58`, `F59`, `F95` |
| M14 | Desktop surface and review (proposed) | open | `F67`, `F69` |
| M15 | Budgets, diagnostics, and coverage (proposed) | open | `F61`, `F91` |
| M16 | Portability and language SDKs (proposed) | open | `F39`, `F40`, `F80`, `F82`, `F83` |
| M17 | Optional clients and surfaces (proposed) | open | `F66`, `F68`, `F71`, `F73`, `F86` |
<!-- /generated:milestones -->

## Deliverables

Every open feature, by priority, with deferred ones last:

<!-- generated:open -->
| ID | Feature | Priority | Milestone | After |
|---|---|---|---|---|
| [F64](roadmap/open/e06-evals.md) | Performance evidence | P2 | M5 |  |
| [F75](roadmap/open/e10-release.md) | Distribution and first run | P2 | M5 |  |
| [F54](roadmap/open/e05-plugins.md) | Subagent command | P2 | M7 | `F5`, `F6` |
| [F99](roadmap/open/e05-plugins.md) | Project instruction bootstrap | P3 | M4 | `F48` |
| [F8](roadmap/open/e01-core.md) | Forked workspace isolation (proposed) | P3 | M7 | `F7`, `F101` |
| [F9](roadmap/open/e01-core.md) | Alternate providers | P3 | M8 | `S129` |
| [F94](roadmap/open/e03-tui.md) | Session preferences | P3 | M8 | `S40`, `F87`, `F92` |
| [F98](roadmap/open/e05-plugins.md) | Local model provider plugin (proposed) | P3 | M8 |  |
| [F103](roadmap/open/e02-cli.md) | Provider management | P3 | M8 | `F9`, `F13`, `F89` |
| [F38](roadmap/open/e04-execution.md) | Broader command permissions (proposed) | P3 | M9 | `F36`, `F37` |
| [F53](roadmap/open/e05-plugins.md) | External subprocess host | P3 | M9 | `F37`, `F81` |
| [F56](roadmap/open/e05-plugins.md) | Web search and fetch (proposed) | P3 | M9 | `F38` |
| [F85](roadmap/open/e05-plugins.md) | External plugin session operations | P3 | M9 | `F53` |
| [F96](roadmap/open/e05-plugins.md) | Prompt template plugin | P3 | M9 | `F45`, `F53` |
| [F97](roadmap/open/e05-plugins.md) | Named agent plugin | P3 | M9 | `F45`, `F54` |
| [F23](roadmap/open/e02-cli.md) | Session library | P3 | M10 | `F19`, `F37` |
| [F26](roadmap/open/e03-tui.md) | Interactive inspection and controls | P3 | M10 |  |
| [F34](roadmap/open/e04-execution.md) | Named persistent shells | P3 | M10 | `F31` |
| [F65](roadmap/open/e07-desktop.md) | Session RPC service (proposed) | P3 | M10 | `F4` |
| [F76](roadmap/open/e10-release.md) | Self-update | P3 | M10 |  |
| [F58](roadmap/open/e05-plugins.md) | Dynamic workflows | P3 | M13 | `F5`, `F6`, `F36` |
| [F59](roadmap/open/e05-plugins.md) | Auto-merge plugin | P3 | M13 | `F58` |
| [F95](roadmap/open/e05-plugins.md) | GitHub issue and PR mentions | P3 | M13 | `F45`, `F59` |
| [F100](roadmap/open/e02-cli.md) | Local automations (proposed) | P3 | M13 |  |
| [F57](roadmap/open/e05-plugins.md) | Language-server integration (proposed) | P4 | M14 | `F37` |
| [F67](roadmap/open/e07-desktop.md) | Visual session inspector | P4 | M14 | `F22`, `F65` |
| [F69](roadmap/open/e07-desktop.md) | Additional desktop inputs | P4 | M14 |  |
| [F93](roadmap/open/e03-tui.md) | Keybindings | P4 | M14 |  |
| [F115](roadmap/open/e03-tui.md) | Diff review (proposed) | P4 | M14 | `F37` |
| [F116](roadmap/open/e03-tui.md) | Plan mode (proposed) | P4 | M14 | `F37` |
| [F61](roadmap/open/e06-evals.md) | Acceptance and transport coverage | P4 | M15 | `F65` |
| [F91](roadmap/open/e02-cli.md) | Headless run contract extensions | P4 | M15 | `F18` |
| [F39](roadmap/open/e04-execution.md) | Linux containment | P4 | M16 | `F31`, `S129` |
| [F40](roadmap/open/e04-execution.md) | Container execution | P4 | M16 | `F31`, `S129` |
| [F82](roadmap/open/e11-sdk.md) | Python SDK | P4 | M16 | `F81`, `F53`, `F80` |
| [F83](roadmap/open/e11-sdk.md) | TypeScript SDK | P4 | M16 | `F82` |
| [F41](roadmap/open/e04-execution.md) | Native Windows runtime | P5 | M16 |  |
| [F80](roadmap/open/e11-sdk.md) | Version compatibility | P5 | M16 |  |
| [F120](roadmap/open/e10-release.md) | Native Windows distribution | P5 | M16 | `F41`, `F75` |
| [F30](roadmap/open/e03-tui.md) | Read-only terminal viewing (proposed) | P5 | M17 | `F70` |
| [F66](roadmap/open/e07-desktop.md) | Shared desktop sessions | P5 | M17 | `F65` |
| [F68](roadmap/open/e07-desktop.md) | Extensions and canvases | P5 | M17 | `F66` |
| [F70](roadmap/open/e07-desktop.md) | Cross-client read-only following (conditional) | P5 | M17 | `F65` |
| [F71](roadmap/open/e08-web.md) | Browser surface | P5 | M17 | `F65`, `F36` |
| [F73](roadmap/open/e09-editor.md) | Agent Client Protocol adapter | P5 | M17 | `F4` |
| [F86](roadmap/open/e02-cli.md) | Surface entry points | P5 | M17 | `F46` |
| [F62](roadmap/open/e06-evals.md) | Harbor benchmark and baseline (deferred) |  | M2 | `F18` |
| [F63](roadmap/open/e06-evals.md) | FreeHand parity (deferred) |  | M2 | `F62` |
<!-- /generated:open -->

Each count links to the file that holds those features:

<!-- generated:epics -->
| ID | Epic | Open features | Delivered features |
|---|---|---|---|
| E1 | Core Agent Harness | [2](roadmap/open/e01-core.md) | [20](roadmap/delivered/e01-core.md) |
| E2 | CLI | [5](roadmap/open/e02-cli.md) | [10](roadmap/delivered/e02-cli.md) |
| E3 | TUI | [6](roadmap/open/e03-tui.md) | [13](roadmap/delivered/e03-tui.md) |
| E4 | Execution Engine | [5](roadmap/open/e04-execution.md) | [6](roadmap/delivered/e04-execution.md) |
| E5 | Plugin Runtime | [12](roadmap/open/e05-plugins.md) | [13](roadmap/delivered/e05-plugins.md) |
| E6 | Evaluation Harness | [4](roadmap/open/e06-evals.md) | [1](roadmap/delivered/e06-evals.md) |
| E7 | Desktop App | [6](roadmap/open/e07-desktop.md) | 0 |
| E8 | Web Interface | [1](roadmap/open/e08-web.md) | 0 |
| E9 | Editor Interface | [1](roadmap/open/e09-editor.md) | 0 |
| E10 | Release Tooling | [3](roadmap/open/e10-release.md) | [4](roadmap/delivered/e10-release.md) |
| E11 | Plugin SDK | [3](roadmap/open/e11-sdk.md) | [2](roadmap/delivered/e11-sdk.md) |
<!-- /generated:epics -->

## Deferred

Recorded here so these do not get re-proposed as new scope. Each needs an owner
decision before it becomes a feature.

- **First Harbor benchmark baseline and FreeHand parity.** Recording the first live baseline (`S173`) and reaching FreeHand parity (`F63`) are deferred until a frontier-model run is scheduled; the harness and fixed task subset (`F62`) are in place, and the closed M2 gate does not wait on the run.
- **Spend limits and automatic compaction.** Deferred out of the daily-driver gate
  into the `budgeting` and compaction plugins (`F12` in `M15`, `F11` in `M4`). Core
  keeps no default cap and never compacts on its own; re-propose only as a plugin
  change.
- **Plan and execute mode.** A no-write planning phase before execution is not
  committed. `S82` keeps the evaluation open; nothing may be built on it first.
- **Model-managed task tracking.** A todo/task list the model updates is not
  committed. Long sessions show models stop maintaining such a list, so a design
  is needed before it is specced.
- **Notebook (`.ipynb`) input.** `S276` covers PDF only; notebooks wait for a
  concrete use case.
- **Interactive provider login.** `F13` stores credentials and redacts secrets
  instead. A browser OAuth flow for a provider may be added later; MCP OAuth
  (`S307`) is the exception because the server requires it.
- **Vim and modal editing.** `S300` holds it behind stable keybinding overrides.
- **Provider model variants.** A `#variant` model suffix is not adopted. One
  reasoning level per turn (`F87`) carries this intent; a provider-specific
  preset list is not planned.
- **Shell completions and feedback upload.** Not scheduled. `F90` covers
  diagnostics only.
- **Standing goals.** A `/goal`-style objective that keeps working across turns
  is deferred. It needs the same execution model as self-waking loops, and a
  long-lived objective is not yet distinguishable from an automation (`F100`).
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
