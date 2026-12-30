---
type: Roadmap
title: "E6 Evaluation Harness: open"
description: "Unfinished features and slices of the Evaluation Harness epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E6 — Evaluation Harness: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e06-evals.md](../delivered/e06-evals.md)

- [ ] **F62 — Harbor benchmark and baseline** (M13) (P2) ([harness](../../../quality/README.md), after `F18`)
  - [x] **S169** — Install the musl Servo build in Harbor containers and record usage, completion, and exit status.
  - [x] **S170** — Commit the fixed list of public tasks in `quality/src/servo_bench/benchmark/tasks.txt` before recording the first baseline: 18 of Terminal-Bench 4.1.
  - [x] **S171** — Price tokens with fixed rates; report per-task outcomes, tokens, cost, and wall time and their totals.
  - [x] **S172** — Distinguish infrastructure errors from failures and exclude them from the pass rate with a note.
  - [ ] **S173** — Record the first run of Servo against OpenCode, three times on each task.
  - [x] **S267** — Start the benchmark and the evals from a command each, `python -m servo_bench benchmark run` and `evals run`, and from a workflow each that waits for the owner's approval.
- [ ] **F214 — Feature evals** (M13) (P2) (after `F62`) ([spec](../../tech/quality.md#testing-strategy))
  - [x] **S1024** — Run memory, goals, subagents, and a workflow on and off on tasks with hidden checks, within a limit of money, and report each difference with its range.
  - [ ] **S1025** — Record the first results, with eight goal tasks and eight wide ones.
- [ ] **F133 — Permission reviewer measurement** (M13) (P2) (after `F62`, `F124`) ([spec](../../tech/auto-permissions.md#measuring-it))
  - [ ] **S521** — Measure `auto` on a labelled set of commands as part of the harness evals, for each reviewer and context level, so that the recommended reviewer and the cutoffs stop being estimates.
