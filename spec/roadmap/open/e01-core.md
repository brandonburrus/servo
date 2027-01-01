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

- [ ] **F138 — Cloud sessions (proposed)** (M21) (P5) (after `F137`)
  - [ ] **S578** — Decide how a session runs in a cloud environment such as AgentCore: starting it, its credentials, its files, and surviving the environment's time limits.
- [ ] **F132 — Programmatic tool calling (proposed)** (M19) (P4)
  - [ ] **S538** — Decide whether the model can call commands from code with typed results through `bash`, or needs a second tool, and how that is sandboxed; a second tool needs an ADR that amends [ADR-0001](../../adr/0001-single-bash-tool-progressive-disclosure.md).
- [ ] **F130 — Bedrock and Vertex sign-in** (M21) (P5) (after `F9`)
  - [ ] **S535** — Sign in to Amazon Bedrock with AWS credentials.
  - [ ] **S536** — Sign in to Google Vertex AI with Google Cloud credentials.
- [ ] **F219 — ChatGPT plans** (M20) (P4) (after `F103`) ([spec](../../tech/chatgpt-plans.md))
  - [ ] **S1048** — Read OpenAI's own pages in full and correct the spec, because its facts come from summaries and another tool's code. Nothing is sent to OpenAI.
  - [ ] **S1049** — Sign in with a ChatGPT plan from `/provider add`, keep the tokens in the keychain, and renew them without two sessions colliding (after `S1048`).
  - [ ] **S1050** — Say what the plan can't do: refuse the fields and the cost limit that don't work, report a used-up plan with its reset time, and ask once before work in the background (after `S1049`).
