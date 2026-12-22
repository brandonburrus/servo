---
type: Roadmap
title: "E1 Core Agent Harness: open"
description: "Unfinished features and slices of the Core Agent Harness epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E1 — Core Agent Harness: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e01-core.md](../delivered/e01-core.md)

- [ ] **F8 — Forked workspace isolation** (M11) (P2) (after `F7`, `F101`)
  - [ ] **S21** — Keep documentable boundaries between transcript forks and optional Git worktrees.
  - [ ] **S22** — Demonstrate isolated file changes without modifying or automatically deleting the source workspace.
- [ ] **F9 — Alternate providers** (M10) (P2) (after `S129`)
  - [ ] **S23** — Run a session through an Anthropic Messages provider plugin (`messages`).
  - [ ] **S24** — Run a session through an OpenAI Responses provider plugin (`responses`), sending the whole conversation each time and storing nothing on the server.
  - [ ] **S529** — Run a session through a Google Generate Content provider plugin (`generate_content`).
  - [ ] **S25** — Verify each provider is a deterministic encoder and does not replace the canonical transcript.
- [ ] **F126 — Model and capability discovery** (M10) (P2) (after `F112`) ([ADR-0053](../../adr/0053-discover-models-and-capabilities.md))
  - [ ] **S524** — Read undeclared effort levels and image and PDF input from the models.dev catalog, and send an effort level that no source lists with a warning instead of refusing it.
  - [ ] **S525** — List the models an endpoint publishes when the owner adds, tests, or lists a provider, and at most daily after a session has used it (after `F103`).
  - [ ] **S526** — Rank a declaration, then what the endpoint publishes, then the catalog, then the default, and name the source wherever a value is shown.
  - [ ] **S527** — Probe an endpoint with paid requests only on an explicit owner command, and record only what a rejection proves.
- [ ] **F127 — Backup model** (M10) (P2) (after `F103`)
  - [ ] **S530** — Continue on a configured backup model when a provider is down or rate-limited after its retries, record the switch in the log, and tell the owner.
- [ ] **F132 — Programmatic tool calling (proposed)** (M15) (P4)
  - [ ] **S538** — Decide whether the model can call commands from code with typed results through `bash`, or needs a second tool, and how that is sandboxed; a second tool needs an ADR that amends [ADR-0001](../../adr/0001-single-bash-tool-progressive-disclosure.md).
- [ ] **F130 — Bedrock and Vertex sign-in** (M17) (P5) (after `F9`)
  - [ ] **S535** — Sign in to Amazon Bedrock with AWS credentials.
  - [ ] **S536** — Sign in to Google Vertex AI with Google Cloud credentials.
