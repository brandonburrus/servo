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

- [ ] **F8 — Forked workspace isolation** (M11) (P2) (after `F7`, `F101`) ([ADR-0059](../../adr/0059-forks-get-a-worktree.md), [spec](../../tech/fork-worktrees.md))
  - [ ] **S21** — Give a fork its own worktree and branch by default, with `--here` to share the source's folder, and tell its model which folder and files it has.
  - [ ] **S563** — Start a fork from the files of the forked turn or the current ones, asking when they differ, from a snapshot taken at the end of each turn with the commit that was checked out.
  - [ ] **S564** — Bring a fork's changes back with `/fork take` and `servo session take`, uncommitted and all or none, taking only what is new the next time, and reverse it with `--undo`.
  - [ ] **S22** — Leave the source's checkout, index, and stash unchanged by a fork, remove only a worktree that was never used, and make it again on resume.
- [ ] **F9 — Alternate providers** (M10) (P2) (after `S129`) ([ADR-0057](../../adr/0057-provider-apis-and-thinking.md), [spec](../../tech/provider-apis.md))
  - [ ] **S23** — Run a session through an Anthropic Messages provider plugin (`messages`).
  - [ ] **S24** — Run a session through an OpenAI Responses provider plugin (`responses`), sending the whole conversation each time and storing nothing on the server.
  - [ ] **S553** — Run a session through a Google Interactions provider plugin (`interactions`), storing nothing on the server.
  - [ ] **S529** — Run a session through the same plugin's Generate Content API (`generate_content`), which gateways serve.
  - [ ] **S554** — Send a model's thinking back only to one that can read it, and on `messages` only while the conversation before it is what was sent, by a digest in the log.
  - [ ] **S25** — Verify each provider is a deterministic encoder and does not replace the canonical transcript.
  - [ ] **S555** — Check each API against its real provider with `task test:live`, on request and never in CI.
- [ ] **F126 — Model and capability discovery** (M10) (P2) (after `F112`) ([ADR-0053](../../adr/0053-discover-models-and-capabilities.md))
  - [ ] **S524** — Read undeclared effort levels and image and PDF input from the models.dev catalog, and send an effort level that no source lists with a warning instead of refusing it.
  - [ ] **S525** — List the models an endpoint publishes when the owner adds, tests, or lists a provider, and at most daily after a session has used it (after `F103`).
  - [ ] **S526** — Rank a declaration, then what the endpoint publishes, then the catalog, then the default, and name the source wherever a value is shown.
  - [ ] **S527** — Probe an endpoint with paid requests only on an explicit owner command, and record only what a rejection proves.
- [ ] **F127 — Backup model** (M10) (P2) (after `F103`) ([spec](../../tech/provider-setup.md#backup-models))
  - [ ] **S530** — Continue on the next model of a backup list when a provider is down or rate-limited after its retries, also in the middle of a turn, skipping one that cannot do the work, and tell the owner.
  - [ ] **S556** — Ask before switching when configured to, stay on the backup until the owner chooses a model, and return to the main one on resume.
- [ ] **F132 — Programmatic tool calling (proposed)** (M15) (P4)
  - [ ] **S538** — Decide whether the model can call commands from code with typed results through `bash`, or needs a second tool, and how that is sandboxed; a second tool needs an ADR that amends [ADR-0001](../../adr/0001-single-bash-tool-progressive-disclosure.md).
- [ ] **F130 — Bedrock and Vertex sign-in** (M17) (P5) (after `F9`)
  - [ ] **S535** — Sign in to Amazon Bedrock with AWS credentials.
  - [ ] **S536** — Sign in to Google Vertex AI with Google Cloud credentials.
