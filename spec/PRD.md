---
type: Product Requirements Document
title: Servo PRD
description: Vision, problem, users, success metrics, and scope for Servo, the personal AI coding agent harness.
tags: [spec, product]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# Servo PRD

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](ARCHITECTURE.md) · **Delivery**: [Roadmap](ROADMAP.md)

This is the why. It states what Servo is for, who it serves, what counts as working, and what is deliberately out of scope. Feature-level requirements are in [product/requirements.md](product/requirements.md); delivery status is in the [roadmap](ROADMAP.md).

## Vision

Servo is a personal AI coding agent harness that its owner controls end to end. The model gets almost nothing: a short descriptive prompt, a single bash tool, and an index of commands it can discover on demand. The human gets everything a mature harness offers: a polished terminal UI, sessions that survive crashes, full visibility into what the model sees, and later a desktop app with canvases and extensions. Every feature beyond the core loop is a plugin, including the built-in ones, so any of them can be removed and anything can be added without touching the core.

**The model or the user acts.** Servo carries out what one of them started and tells the model what it needs to know at the right moment. Servo acts by itself only as a guardrail (the sandbox, permissions, hiding secrets) and for bookkeeping nobody has to think about (the snapshots behind `/undo`). Every feature is held to this ([ADR-0146](adr/0146-the-model-or-the-user-acts.md)).

## Problem Statement

The owner daily-drives Claude Code and the GitHub Copilot app and values their extensibility and quality-of-life features: subagents, `/btw` side questions, voice, workflows, canvases (such as the browser canvas), extensions, and built-in PR merge workflows. Those harnesses also hard-code large prompts, dozens of tools, reminders, and automatic compaction, which the owner cannot strip out or reshape.

Microsoft's FreeHand shows the opposite approach wins with frontier models: one bash tool, a ~200-word prompt, and a model-managed context scored highest and cost least against first-party harnesses across five benchmarks. But FreeHand lacks the mature features above, is built in a language the owner does not want to own, and its agent loop is not designed to be reshaped by plugins.

Today the owner copes by switching between harnesses per task and living with behavior they cannot change. That fails because no single tool gives both a minimal, model-respecting core and the human-facing features, under the owner's full control.

## Target Users

| Persona | Role and context | Key characteristic |
|---|---|---|
| Daily driver (the owner) | Solo developer using an agent harness for most coding work in the terminal now, in a desktop app later | Uses frontier models only; wants to see and change everything the harness does |
| Plugin author (the owner) | Extends Servo with new commands, providers, executors, and UI | Writes Rust first, Python second, TypeScript third |
| Evaluator (the owner) | Measures Servo against its own recorded baseline after changes | Needs repeatable, comparable runs with score, cost, and time |

Other people using Servo is possible later (source-available license), but no v1 decision is made for them.

## Success Metrics

| Metric | Target | How measured |
|---|---|---|
| Terminal dogfood | The owner completes at least one real multi-file change to the Servo repository entirely inside Servo's terminal UI | Session log for that change exists; the change is merged |
| Core stability under extension | After Terminal MVP, no feature requires changes to the agent loop itself (additions to the plugin interface are allowed) | Review of each feature's change set |
| Model-facing surface | The base prompt the model sees, excluding the command index, stays at or under 150 tokens | `servo session inspect --system-prompt` output, measured per release |
| Crash safety | 100% of sessions killed mid-turn resume with full conversation history | Automated kill-and-resume test in the suite |
| Eval baseline | Score, tokens, cost, and time are recorded for Servo and OpenCode on a fixed set of 18 benchmark tasks with one model, and for memory, goals, subagents, and workflows on against off | Eval run output stored per run |
| Warm-prefix reuse | On a provider that caches, a turn whose prefix is unchanged bills fewer full-price input tokens than the same turn without caching | Recorded usage per turn, compared per provider |
| Habitual use | Servo is used for at least 5 sessions per week for 4 consecutive weeks | Session store counts |

## Scope

Servo's central workflow is a durable terminal coding session backed by a
minimal model interface and removable plugins. The same session contracts
support headless runs, inspection, evaluation, and other frontends. See the
[roadmap](ROADMAP.md) for feature placement and milestone gates, and
[`spec/DESIGN.md`](DESIGN.md) for the visual system both terminal surfaces are
drawn in — a terminal system with no browser or mobile conventions, because those are
the only surfaces that ship.

macOS workspace containment is the default on macOS, with the network
open by default; a command the sandbox refused can be run once more with the owner's
approval (`F36`). On an owner-capable interactive surface the model can ask the
owner one question through the core `ask-user` command (`F29`): free-form text or
single-select/multi-select choices, with an optional title. The answer is
information returned as command output, never permission or approval, and a
headless or child session has no owner to ask. Spend and length limits and automatic
compaction stay out of core: each is a plugin (`F12`, `F11`) that does nothing
unless it is installed and configured, so an unconfigured install has no cap and
never compacts on its own. OTLP tracing is opt-in and only for user-configured
or automated-testing tracing, never for product analytics.

### Out of scope

- A swappable agent loop: the loop is fixed and small; plugins observe, modify, and drive it but never replace it. Reopen if two or more planned features cannot be built on the extension points.
- Tuning for weaker models: Servo targets frontier models, matching FreeHand's finding that minimal harnesses underperform with weaker ones. Reopen if the owner needs a cheaper model as a daily driver.
- Interactive programs inside bash (editors, password prompts, pagers): commands run without a terminal attached. Reopen if a common workflow cannot avoid them.
- A background service that owns sessions: each session runs in a process of its own, which can outlive its terminal ([ADR-0062](adr/0062-a-session-has-its-own-host.md)). A small service for schedules and triggers may come with automations. It starts sessions and never holds one.
- A sandbox as a Terminal MVP requirement: local commands run with the owner's permissions, as in FreeHand. Containment is a separate delivery goal.
- Homebrew distribution and a plugin marketplace of Servo's own: no audience yet. [Agent Plugins](tech/agent-plugins.md) can be picked from a list that somebody else publishes. Reopen when other users appear.
