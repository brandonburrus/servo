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

- [ ] **F137 — Attach over SSH (proposed)** (M15) (P3) (after `F136`)
  - [ ] **S577** — Attach a local surface to a session on another machine over SSH, with no new server or login.
- [ ] **F138 — Cloud sessions (proposed)** (M21) (P5) (after `F137`)
  - [ ] **S578** — Decide how a session runs in a cloud environment such as AgentCore: starting it, its credentials, its files, and surviving the environment's time limits.
- [ ] **F189 — Usage outlives its session** (M10) (P2) (after `F188`, `F23`, `F135`) ([ADR-0116](../../adr/0116-usage-outlives-its-session.md), [spec](../../tech/usage-records.md#usage-that-outlives-its-session))
  - [ ] **S896** — Keep what a deleted session used in `usage/kept.jsonl`, for `servo session rm`, `/sessions`, `over_limit: "delete"`, and `--no-session`, with nothing that was said.
  - [ ] **S897** — Count it in `servo usage`, `--here`, and `/usage`, with the number of deleted sessions in the first line and in `scope.deleted_sessions`.
  - [ ] **S898** — Record the requests of `servo provider test --probe` there, in all sessions and in no project.
- [ ] **F185 — GitHub Copilot and Copilot Fusion** (M11) (P2) (after `F103`) ([ADR-0106](../../adr/0106-github-copilot-through-its-own-runtime.md), [spec](../../tech/copilot.md))
  - [x] **S854** — Run a session on a Copilot model through the installed Copilot CLI, with Servo's prompt and `bash` in place of the CLI's own, from `preset: "copilot"` and its own sign-in.
  - [x] **S855** — Go on after a resume, a compaction, a context edit, or a fork by importing the history from Servo's log.
  - [x] **S856** — Choose Copilot Fusion as a model with its tier as the effort, show its steps as thinking, name the models it used on the turn's closing row, and count the credits of every step as the cost.
  - [ ] **S857** — Verify all three Fusion tiers, the credits, and the sign-in on a real account. All three answered a question on 2026-12-26, and High ran commands.
- [ ] **F132 — Programmatic tool calling (proposed)** (M19) (P4)
  - [ ] **S538** — Decide whether the model can call commands from code with typed results through `bash`, or needs a second tool, and how that is sandboxed; a second tool needs an ADR that amends [ADR-0001](../../adr/0001-single-bash-tool-progressive-disclosure.md).
- [ ] **F130 — Bedrock and Vertex sign-in** (M21) (P5) (after `F9`)
  - [ ] **S535** — Sign in to Amazon Bedrock with AWS credentials.
  - [ ] **S536** — Sign in to Google Vertex AI with Google Cloud credentials.
- [ ] **F199 — Shared user config `~/.agents/servo.json`** (P3) ([ADR-0126](../../adr/0126-shared-user-config.md), [spec](../../tech/config.md))
  - [ ] **S944** — Read `~/.agents/servo.json` as the lowest config layer, below the Servo home's config file, as a user layer that Servo never writes, protect it in the sandbox as that file is, and show it in resolved config and provenance.
