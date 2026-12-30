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

- [ ] **F137 — Attach over SSH** (M15) (P3) (after `F136`) ([spec](../../tech/rpc.md#over-ssh))
  - [x] **S577** — Attach a local surface to a session on another machine over SSH, with no new server or login: `servo --on <machine>` with `-r` or `--cwd`.
  - [x] **S1066** — Connect again by itself after the connection is lost, with what was typed still there.
  - [ ] **S1070** — Show the other machine's sessions with `servo --on <machine>` alone and in `/sessions`, and let `servo session ls` list them.
- [ ] **F138 — Cloud sessions (proposed)** (M21) (P5) (after `F137`)
  - [ ] **S578** — Decide how a session runs in a cloud environment such as AgentCore: starting it, its credentials, its files, and surviving the environment's time limits.
- [ ] **F185 — GitHub Copilot and Copilot Fusion** (M11) (P2) (after `F103`) ([ADR-0106](../../adr/0106-github-copilot-through-its-own-runtime.md), [spec](../../tech/copilot.md))
  - [x] **S854** — Run a session on a Copilot model through the installed Copilot CLI, with Servo's prompt and `bash` in place of the CLI's own, from `preset: "copilot"` and its own sign-in.
  - [x] **S855** — Go on after a resume, a compaction, a context edit, or a fork by importing the history from Servo's log.
  - [x] **S856** — Choose Copilot Fusion as a model with its tier as the effort, show its steps as thinking, name the models it used on the turn's closing row, and count the credits of every step as the cost.
  - [x] **S857** — Verify all three Fusion tiers on a real account. The owner ran them: a question on each and commands on High on 2026-12-26, and Standard and Max on 2026-12-30, which they found good. ([what was run](../../tech/copilot.md#testing))
  - [ ] **S1064** — Verify on a real account [what those runs did not show](../../tech/copilot.md#testing): the Cascade and Critique patterns, a turn from imported history, the billed credits, and the sign-in in the keychain.
- [ ] **F132 — Programmatic tool calling (proposed)** (M19) (P4)
  - [ ] **S538** — Decide whether the model can call commands from code with typed results through `bash`, or needs a second tool, and how that is sandboxed; a second tool needs an ADR that amends [ADR-0001](../../adr/0001-single-bash-tool-progressive-disclosure.md).
- [ ] **F130 — Bedrock and Vertex sign-in** (M21) (P5) (after `F9`)
  - [ ] **S535** — Sign in to Amazon Bedrock with AWS credentials.
  - [ ] **S536** — Sign in to Google Vertex AI with Google Cloud credentials.
- [ ] **F219 — ChatGPT plans** (M20) (P4) (after `F103`) ([spec](../../tech/chatgpt-plans.md))
  - [ ] **S1048** — Read OpenAI's own pages in full and correct the spec, because its facts come from summaries and another tool's code. Nothing is sent to OpenAI.
  - [ ] **S1049** — Sign in with a ChatGPT plan from `/provider add`, keep the tokens in the keychain, and renew them without two sessions colliding (after `S1048`).
  - [ ] **S1050** — Say what the plan can't do: refuse the fields and the cost limit that don't work, report a used-up plan with its reset time, and ask once before work in the background (after `S1049`).
