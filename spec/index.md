---
okf_version: "0.3"
title: Servo specification
description: Source of truth for what Servo is for, how it is built, what ships when, and why each decision was made. Read this before changing design or behavior.
license: FSL-1.1-MIT
---

# Servo specs

Servo is a personal AI coding agent harness written in Rust. The model gets a
minimal surface: one bash tool, a short prompt, and on-demand command discovery.
Every other feature, the terminal UI included, is a plugin. It is inspired by
[microsoft/FreeHand](https://github.com/microsoft/FreeHand).

The spec is the source of truth, not a historical record. When behavior moves,
the spec moves in the same change. Resolve drift directly and immediately; if the
correct resolution is unclear, stop and raise it with the owner before
continuing.

## Start here

* [Servo PRD](PRD.md) - Vision, problem, users, success metrics, and scope for Servo, the personal AI coding agent harness. Start here for *what* and *why*.
* [Servo roadmap](ROADMAP.md) - The delivery index: every open feature, the milestones, and the file under [roadmap/](roadmap/index.md) that holds each epic's features and slices. Start here for *when*.
* [Servo architecture](ARCHITECTURE.md) - How Servo is built: constraints, system context, crate map, plugin summary, and the decision and risk registers. Start here for *how*, then follow a topic spec.

## Product specs

* [Product specs](product/index.md) - Journeys, acceptance-level requirements, and open product questions.

## Technical specs

* [Technical specs](tech/index.md) - The agent loop, providers, executors, sessions, configuration, surfaces, quality gates, extensions, the plugin system, the protocols, and the documentation site.

## Decisions

* [Architecture Decision Records](adr/index.md) - The decisions behind the architecture, why each was made, and what was rejected.

## Reviews

* [Code review](CODE_REVIEW.md) - Ranked findings from a deep review of the code, architecture, build, and roadmap, dated 2026-12-19, with the spec drift it fixed and what is still open.

## Convention

Feature work has a deliverable ID in the [roadmap](ROADMAP.md) before it reaches
`main`. Each slice and feature in the roadmap carries a stable ID; cite the ID in
commits, PRs, and specs rather than paraphrasing the work.
