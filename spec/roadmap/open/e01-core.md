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
- [ ] **F232 — Pictures for the model** (P1) (after `F14`) ([spec](../../tech/pictures.md)). The owner chose it on 2026-12-31 as the next thing to build.
  - [ ] **S1101** — Look at up to 4 picture files with `view-image <path>...`, or at a part of one with `--region`, read through the executor, so that it opens what `cat` could. Core makes each picture fit, for `browser picture` too (`CommandIo::pictures`).
  - [ ] **S1102** — Show the model the pictures that an MCP server returns, up to 4 for each call, and say in the output which were not shown and why (after `S1101`).
- [ ] **F231 — Messages between sessions** (P3) (after `F187`) ([ADR-0172](../../adr/0172-sessions-can-ask-and-message-each-other.md), [spec](../../tech/session-messages.md)). The owner approved the [mock](https://claude.ai/artifact/4jU8UmfVXCrRCFr3vFPuii) on 2026-12-31 and to build it.
  - [x] **S1095** — List the other sessions of the project with `session ls`, or of every project with `--all`, and answer `session ask <id> "<question>"` from a copy of an open or saved one, with the cost and the limits of the session that asks. `session_messages: "off"` removes it. Evidence: `core/src/others/`, `testing/e2e/tests/hosts/others.rs`.
  - [ ] **S1096** — Name a session in the prompt field with `&"Title"` or `&<id>`, picked from a list that can widen to all projects, and tell the model which one is meant (after `S1095`).
  - [ ] **S1097** — Hold a session to the stricter limits of one that wrote to it until the owner writes there: mode, rules, sandbox, network, approvals, and what its owner said before, for its agents too, through a chain, and after a resume.
  - [ ] **S1098** — Message an open session with `session send <id> "<message>"`, shown in both, refused after `session_message_limit` messages without the owner, and only to named sessions with `session_messages: "named"` (after `S1095`, `S1097`).
  - [ ] **S1099** — Wait for a session with `wake <id>`, which fires when it is finished, was stopped, or crashed, and is refused when that session waits for this one. Its last reply brings its limits (after `S1097`).
- [ ] **F132 — Programmatic tool calling (proposed)** (M19) (P4)
  - [ ] **S538** — Decide whether the model can call commands from code with typed results through `bash`, or needs a second tool, and how that is sandboxed; a second tool needs an ADR that amends [ADR-0001](../../adr/0001-single-bash-tool-progressive-disclosure.md).
- [ ] **F130 — Bedrock and Vertex sign-in** (M21) (P5) (after `F9`)
  - [ ] **S535** — Sign in to Amazon Bedrock with AWS credentials.
  - [ ] **S536** — Sign in to Google Vertex AI with Google Cloud credentials.
- [ ] **F219 — ChatGPT plans** (M20) (P4) (after `F103`) ([spec](../../tech/chatgpt-plans.md))
  - [ ] **S1048** — Read OpenAI's own pages in full and correct the spec, because its facts come from summaries and another tool's code. Nothing is sent to OpenAI.
  - [ ] **S1049** — Sign in with a ChatGPT plan from `/provider add`, keep the tokens in the keychain, and renew them without two sessions colliding (after `S1048`).
  - [ ] **S1050** — Say what the plan can't do: refuse the fields and the cost limit that don't work, report a used-up plan with its reset time, and ask once before work in the background (after `S1049`).
