---
type: Roadmap
title: Servo roadmap
description: "The delivery index: how features, slices, and milestones are written, where each one is, and what is deferred."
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

- **Work to pick up:** `task spec:roadmap` prints every open feature by priority, then
  read the one file its ID links to.
- **How far the milestones and epics are:** the same command prints a table of each.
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
- **After any edit under `roadmap/`:** run `task spec:check`. The tables are printed and not
  kept in this file, where each branch that finished a feature would conflict with the others.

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
  `S345` (folded into `S331`); `F63`, `F94`, `F96`, `F98`, `F99`, `S174`,
  `S301`, `S302`, `S315` to `S317`, `S321`, `S322`, `S334` to `S336`, `S555`, `F167`, and `S756` (dropped); `F97` and `S318` (folded into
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

## Deliverables

`task spec:roadmap` prints the open features by priority, with deferred ones last, and the
open and delivered features of each epic. The text of each is under [roadmap/](roadmap/index.md).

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
- **Plugins as separate programs.** The [external plugin protocol](tech/protocols.md#external-plugin-protocol) (`F53`, `F85`) and its
  Python and TypeScript SDKs (`F82`, `F83`) are parked until there is a use that packages (`F183`) and MCP servers do not
  cover. A slash command alone is not one. They extend the owner's Servo. [Agents in code](tech/agent-sdk.md) (`F226` to `F228`) are other programs, and are planned. [Widgets](tech/widgets.md) (`F224`) take a few of its methods and leave the rest parked.
- **Evidence at the end of a task.** Parked (`F222`). The owner liked the idea and the mock, and wants other work first.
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
- **More from the GitHub Action.** The action (`F156`) runs a task. A built-in
  pull request review is parked, and so is answering `@servo` in comments. The owner lists the
  action in GitHub's Marketplace after its first release.
- **Feedback upload.** Not scheduled. `F90` covers
  diagnostics only.
- **ACP version 2.** Parked while it is a preview. `servo acp` (`F73`) speaks version 1. Revisit when Zed offers version 2 to everyone.
- **The public ACP registry.** Servo is listed there from 1.0 on, not while breaking changes are common ([editors](tech/editors.md)).
- **Webhooks for automations.** Parked. Schedules and checks (`F100`) cover most of it without anything that listens for a
  call from outside. A tunnel of the owner's own is the likely form.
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
