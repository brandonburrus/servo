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
