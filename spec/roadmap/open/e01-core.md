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

- [ ] **F8 — Forked workspace isolation** (M12) (P2) (after `F7`, `F101`) ([ADR-0059](../../adr/0059-forks-get-a-worktree.md), [spec](../../tech/fork-worktrees.md))
  - [ ] **S21** — Give a fork its own worktree and branch by default, with `--here` to share the source's folder, and tell its model which folder and files it has.
  - [ ] **S563** — Start a fork from the files of the forked turn or the current ones, asking when they differ, from a snapshot taken at the end of each turn with the commit that was checked out.
  - [ ] **S564** — Bring a fork's changes back with `/fork take` and `servo session take`, uncommitted and all or none, taking only what is new the next time, and reverse it with `--undo`.
  - [ ] **S22** — Leave the source's checkout, index, and stash unchanged by a fork, remove only a worktree that was never used, and make it again on resume.
- [ ] **F148 — Worktree and feedback fixes** (P1) (after `F101`) ([ADR-0072](../../adr/0072-linked-worktrees-inherit-trust.md), [spec](../../tech/config.md))
  - [x] **S640** — Trust a registered linked worktree of a trusted checkout when every `.servo.json` and `SKILL.md` it has is byte-identical there, and say which file differs when it is not; MCP approvals stay with the root they were given for until the owner decides. ([trust.rs](../../../core/src/trust.rs), [worktree.rs](../../../cli/src/worktree.rs), [E2E](../../../testing/e2e/tests/worktree.rs))
  - [x] **S641** — Name a worktree's branch with `worktree.default_prefix` alone, for a typed name too, and mark it in git config so removal still deletes only Servo's own branches, `servo/*` ones included. ([git.rs](../../../plugins/worktree/src/git.rs), [worktree.rs](../../../cli/src/worktree.rs), [E2E](../../../testing/e2e/tests/worktree.rs))
  - [x] **S642** — Show activity while `/new`, `/resume`, `/reload`, any slow command, and a new worktree are being opened, including the first prompt's. ([frontend.rs](../../../plugins/tui/src/frontend.rs), [activity.rs](../../../plugins/worktree/src/activity.rs))
  - [x] **S643** — Start `/new` in the session's directory rather than the one `servo` was launched in. ([commands.rs](../../../plugins/tui/src/commands.rs))
  - [ ] **S644** — Use the main checkout's MCP approvals in a worktree that inherits its trust, if the owner decides they carry over.
- [ ] **F136 — Detached sessions** (M9) (P1) (after `F65`, `F38`) ([ADR-0062](../../adr/0062-a-session-has-its-own-host.md), [spec](../../tech/detached-sessions.md))
  - [ ] **S570** — Run each interactive session in a process of its own that has no terminal, found from files and locks with no central service, and undisturbed by an update of Servo.
  - [ ] **S571** — Leave a session with `/detach` and come back with `servo session attach`, find running ones with `servo session ls`, end one with `servo session stop`, ask on `/quit` when work is running, and offer to stop and open again a session whose host is too old.
  - [ ] **S572** — Keep a session working when its terminal is lost, unless the owner sets otherwise.
  - [ ] **S573** — Let several terminals use one session at once, each able to type and to answer, with a queued message in the log and shown as not sent when its host ended first.
  - [ ] **S574** — Let questions wait while nobody is attached, or refuse them at once or after a time with `session.on_ask_detached`, and tell the owner with a system notification.
  - [ ] **S575** — Start a session and leave it with `servo run -d|--detach`, and wait for its result with `servo session wait`, with its limits and outcome in the log.
  - [ ] **S576** — Send a message to a running or saved session with `servo session send`, marking text from elsewhere with `--from` so that it never counts as the owner speaking.
  - [ ] **S579** — Move the slash commands that act on a session out of the terminal's crate into a plugin of their own.
- [ ] **F137 — Attach over SSH (proposed)** (M15) (P3) (after `F136`)
  - [ ] **S577** — Attach a local surface to a session on another machine over SSH, with no new server or login.
- [ ] **F138 — Cloud sessions (proposed)** (M18) (P5) (after `F137`)
  - [ ] **S578** — Decide how a session runs in a cloud environment such as AgentCore: starting it, its credentials, its files, and surviving the environment's time limits.
- [ ] **F9 — Alternate providers** (M11) (P2) (after `S129`) ([ADR-0063](../../adr/0063-provider-apis-and-thinking.md), [spec](../../tech/provider-apis.md))
  - [ ] **S23** — Run a session through an Anthropic Messages provider plugin (`messages`).
  - [ ] **S24** — Run a session through an OpenAI Responses provider plugin (`responses`), sending the whole conversation each time and storing nothing on the server.
  - [ ] **S553** — Run a session through a Google Interactions provider plugin (`interactions`), storing nothing on the server.
  - [ ] **S529** — Run a session through the same plugin's Generate Content API (`generate_content`), which gateways serve.
  - [ ] **S554** — Send a model's thinking back only to one that can read it, and on `messages` only while the conversation before it is what was sent, by a digest in the log.
  - [ ] **S25** — Verify each provider is a deterministic encoder and does not replace the canonical transcript.
  - [ ] **S555** — Check each API against its real provider with `task test:live`, on request and never in CI.
- [ ] **F126 — Model and capability discovery** (M11) (P2) (after `F112`) ([ADR-0053](../../adr/0053-discover-models-and-capabilities.md))
  - [ ] **S524** — Read undeclared effort levels and image and PDF input from the models.dev catalog. Refuse a level that a source rules out, and send one with a warning when no source lists any.
  - [ ] **S525** — List the models an endpoint publishes when the owner adds or tests a provider, refreshes the picker, or opens it with a list over a day old (after `F103`).
  - [ ] **S526** — Settle each value by its own rule when a declaration, the endpoint, and the catalog disagree, and name the source wherever a value is shown.
  - [ ] **S527** — Probe an endpoint with paid requests only on an explicit owner command, and record only what a rejection proves.
- [ ] **F127 — Backup model** (M11) (P2) (after `F103`) ([spec](../../tech/provider-setup.md#backup-models))
  - [ ] **S530** — Continue on the next model of a backup list when a provider is down or rate-limited after its retries, also in the middle of a turn, skipping one that cannot do the work, and tell the owner.
  - [ ] **S556** — Ask before switching when configured to, stay on the backup until the owner chooses a model, and return to the main one on resume.
- [ ] **F132 — Programmatic tool calling (proposed)** (M16) (P4)
  - [ ] **S538** — Decide whether the model can call commands from code with typed results through `bash`, or needs a second tool, and how that is sandboxed; a second tool needs an ADR that amends [ADR-0001](../../adr/0001-single-bash-tool-progressive-disclosure.md).
- [ ] **F130 — Bedrock and Vertex sign-in** (M18) (P5) (after `F9`)
  - [ ] **S535** — Sign in to Amazon Bedrock with AWS credentials.
  - [ ] **S536** — Sign in to Google Vertex AI with Google Cloud credentials.
