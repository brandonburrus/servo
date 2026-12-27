---
type: Roadmap
title: "E6 Evaluation Harness: delivered"
description: "Finished features and slices of the Evaluation Harness epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E6 — Evaluation Harness: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e06-evals.md](../open/e06-evals.md)

- [x] **F60 — Offline regression harness** (M1) ([testkit](../../../testing/testkit), [scenarios](../../../testing/e2e/scenarios), [task gate](../../../Taskfile.yml))
  - [x] **S162** — Drive sessions in-process with scripted model responses and fakes instead of a live provider.
  - [x] **S163** — Run the real binary against YAML scenarios and a mock HTTP/SSE endpoint, including kill-and-resume and hosted commands.
  - [x] **S164** — Exercise the terminal behind a PTY; snapshot key rendered views and the composed system prompt.
  - [x] **S165** — Include the offline suite in the local verification gate.
- [x] **F61 — Acceptance and transport coverage** (M13) (P2)
  - [x] **S166** — [Map](../../product/acceptance-tests.md) every non-human acceptance criterion to the offline tests that prove it; `task spec:lint` fails when one has none.
  - [x] **S167** — Add property coverage for tool-call/result pairing at arbitrary log cuts and deterministic encoding, beyond the existing examples.
- [x] **F64 — Performance evidence** (M13) (P2) ([targets](../../tech/quality.md#performance-targets))
  - [x] **S175** — Record terminal frame timings when `SERVO_TUI_TRACE` names a file. `python3 scripts/tui-bench.py` measures idle startup, keypress-to-render, and RSS ([script](../../../scripts/tui-bench.py)).
  - [x] **S176** — Hold the base prompt to its budget in core and for the published binary (`testing/e2e/tests/inspect.rs`). The estimate needs no correction per provider ([counts](../../tech/quality.md#performance-targets)).
  - [x] **S177** — Measure a bash call and a hosted command in a session of the real binary with `scripts/command-bench.py` (`task bench:commands`), both inside their targets on macOS.
  - [x] **S178** — Measure large-session resume and large-store listing against their targets with criterion benches in `core/benches/resume.rs` and `core/benches/sessions.rs` (`task bench`).
  - [x] **S179** — Measure a streamed reply with `scripts/tui-bench.py --stream`: the wait in the surface against its target, and the whole way from the endpoint beside it.
