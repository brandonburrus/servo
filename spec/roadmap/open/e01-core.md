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
  - [x] **S21** — Give a fork its own worktree and branch by default, with `--here` to share the source's folder, and tell its model which folder and files it has. ([forks.rs](../../../cli/src/forks.rs), [end-to-end](../../../testing/e2e/tests/fork_worktrees.rs))
  - [x] **S563** — Start a fork from the files of the forked turn or the current ones, asking when they differ, from a snapshot taken at the end of each turn with the commit that was checked out, written in the sandbox to a store only that spawn may write (after `F125`). ([turns.rs](../../../plugins/worktree/src/git/turns.rs), [end-to-end](../../../testing/e2e/tests/fork_worktrees.rs))
  - [x] **S564** — Bring a fork's changes back with `/fork take` and `servo session take`, uncommitted and all or none, taking only what is new the next time, and reverse it with `--undo`. ([take.rs](../../../cli/src/forks/take.rs), [page](../../../plugins/commands/src/fork/take.rs), [end-to-end](../../../testing/e2e/tests/hosts/switching.rs))
  - [ ] **S840** — Meet the [performance targets](../../tech/fork-worktrees.md#performance-targets) of a fork, a turn snapshot, and a take in a repository of 10,000 files, measured in a release build.
  - [x] **S22** — Leave the source's checkout, index, and stash unchanged by a fork, remove only a worktree that was never used, and make it again on resume. ([forks.rs](../../../cli/src/forks.rs), [end-to-end](../../../testing/e2e/tests/fork_worktrees.rs))
- [ ] **F137 — Attach over SSH (proposed)** (M15) (P3) (after `F136`)
  - [ ] **S577** — Attach a local surface to a session on another machine over SSH, with no new server or login.
- [ ] **F138 — Cloud sessions (proposed)** (M21) (P5) (after `F137`)
  - [ ] **S578** — Decide how a session runs in a cloud environment such as AgentCore: starting it, its credentials, its files, and surviving the environment's time limits.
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
