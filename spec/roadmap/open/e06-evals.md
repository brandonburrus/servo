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

- [ ] **F62 — Harbor benchmark and baseline** (M13) (P2) ([harness](../../../evals/benchmark/README.md), after `F18`)
  - [x] **S169** — Install the musl Servo build in Harbor containers and record usage, completion, and exit status.
  - [x] **S170** — Commit the fixed stratified 10-task Terminal-Bench 2.0 subset in `evals/benchmark/tasks.txt` before recording the first baseline.
  - [x] **S171** — Price tokens with fixed rates; report per-task outcomes, tokens, cost, and wall time and their totals.
  - [x] **S172** — Distinguish infrastructure errors from failures and exclude them from the pass rate with a note.
  - [ ] **S173** — Record the first reproducible run with one frontier model, before the release binaries.
  - [x] **S267** — Make `task evals:run` build Servo and invoke the benchmark module with task, binary, model, and output.
- [ ] **F133 — Permission reviewer measurement** (M13) (P2) (after `F62`, `F124`) ([spec](../../tech/auto-permissions.md#measuring-it))
  - [ ] **S521** — Measure `auto` on a labelled set of commands as part of the harness evals, for each reviewer and context level, so the owner can set the bar for making it the default and the cutoffs stop being estimates.
- [ ] **F61 — Acceptance and transport coverage** (M13) (P2)
  - [ ] **S166** — Map non-human acceptance criteria to offline cases as their features land.
  - [x] **S167** — Add property coverage for tool-call/result pairing at arbitrary log cuts and deterministic encoding, beyond the existing examples.
