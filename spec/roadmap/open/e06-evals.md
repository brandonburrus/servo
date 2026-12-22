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

- [ ] **F62 — Harbor benchmark and baseline (deferred)** (M2) ([harness](../../../evals/benchmark/README.md), after `F18`)
  - [x] **S169** — Install a musl build in each Harbor container and invoke `servo run --no-stream --json -`, parsing the usage and completion events and recording the exit status.
  - [x] **S170** — Commit the fixed stratified 10-task Terminal-Bench 2.0 subset in `evals/benchmark/tasks.txt` before recording the first baseline.
  - [x] **S171** — Price tokens with fixed rates; report per-task outcomes, tokens, cost, and wall time and their totals.
  - [x] **S172** — Distinguish infrastructure errors from failures and exclude them from the pass rate with a note.
  - [ ] **S173** — Record the first reproducible run with one frontier model. (Deferred until a frontier-model run is scheduled.)
  - [x] **S267** — Make `task evals:run` build Servo and run `task evals:bench`. Implement its scaffolded entry point, `python -m servo_bench run --tasks <file> --servo-bin <path> --model <model> --out <file>`.
- [ ] **F63 — FreeHand parity (deferred)** (M2) (after `F62`)
  - [ ] **S174** — Compare the same tasks and model; reach at least FreeHand's pass rate at no more than 10% higher cost per task.
- [ ] **F64 — Performance evidence** (M5) (P2) ([targets](../../tech/quality.md#performance-targets))
  - [x] **S175** — Record terminal frame timings when `SERVO_TUI_TRACE` names a file. `python3 scripts/tui-bench.py` measures idle startup, keypress-to-render, and RSS ([script](../../../scripts/tui-bench.py)).
  - [ ] **S176** — Wire the base-prompt budget into verification and check whether provider token calibration is needed to meet the documented estimate.
  - [ ] **S177** — Record fresh-shell and dispatcher latency against their targets as the paths become available.
  - [ ] **S178** — Measure large-session resume and large-store listing against their targets.
  - [ ] **S179** — Measure live delta-to-frame latency; report target results separately from instrumentation.
- [ ] **F61 — Acceptance and transport coverage** (M15) (P4) (after `F65`)
  - [ ] **S166** — Map non-human acceptance criteria to offline cases as their features land.
  - [ ] **S167** — Add property coverage for tool-call/result pairing at arbitrary log cuts and deterministic encoding, beyond the existing examples.
  - [ ] **S168** — Drive a full session through the session RPC wire types over an in-process transport once the RPC contract is chosen, beyond individual wire round trips.
