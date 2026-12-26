---
type: Roadmap
title: "E3 TUI: open"
description: "Unfinished features and slices of the TUI epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E3 — TUI: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e03-tui.md](../delivered/e03-tui.md)

- [ ] **F139 — Sessions screen** (M9) (P1) (after `F136`) ([spec](../../tech/sessions-screen.md))
  - [x] **S581** — Show every running session and this project's saved ones with `/sessions`, `servo -s|--sessions [--cwd DIR]`, and `servo session`, grouped by what needs the owner, with what each is doing, no model asked for it, and what finished unseen kept in view. A search filters by title and folder, until `S284` searches everything. `/resume` stays as a second name.
  - [x] **S582** — Switch to a session chosen in the screen, and bring unsent text back with its session after any switch.
  - [x] **S583** — Preview a session without changing it, and from there send it a message, answer its question, and approve its command, never with a part of the command out of view.
  - [ ] **S584** — Start a session in the background from the screen, in this folder or another, and open the screen from plain `servo` when `tui.start` says so.
- [ ] **F94 — Session preferences** (M11) (P2) (after `F87`, `F92`) ([spec](../../tech/session-preferences.md))
  - [ ] **S301** — Say where the effective model, reasoning effort, and delivery come from, read-only when that is configuration.
  - [ ] **S302** — Report which session values changed and when they take effect.
- [ ] **F26 — Interactive inspection and controls** (M12) (P2) ([page](../../../plugins/tui/src/pager.rs), [prompt report](../../../core/src/session.rs), [inspection](../../../core/src/inspect.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [x] **S71** — Show the rendered prompt and sizes through `/system-prompt` (after `F21`). It opens a page with the session's own prompt, exactly as the next request carries it, the size of each contribution and tool, and the budget warning when over; a hook's rewrite of one request is not in it.
  - [x] **S72** — Show background job state in a prompt adornment while running and offer force-stop when idle. ([view](../../../plugins/tui/src/view.rs), [test](../../../plugins/tui/src/view.rs))
  - [x] **S73** — Show the action and accept or cancel a scoped approval (after `F36`).
  - [x] **S228** — `/reload` rerenders the prompt for this session on demand and reports a refresh failure (after `S131`).
  - [x] **S229** — Attach an image, a PDF, or a recording from the TUI, from the clipboard, a pasted path, or an `@` mention, and show what will be submitted with the next turn (after `F14`). ([spec](../../tech/terminal-attachments.md), [test](../../../testing/e2e/tests/tui/attachments.rs))
  - [x] **S841** — Draw an image that a message carried under its row in kitty and Ghostty, and show nothing more anywhere else (after `S229`). ([spec](../../tech/terminal-attachments.md#an-image-in-the-transcript), [code](../../../plugins/tui/src/pictures.rs), [test](../../../testing/e2e/tests/tui/attachments.rs))
  - [ ] **S330** — `/usage` shows the current session's totals and toggles to the aggregate (`S328`), naming the scope in view (after `F12`).
  - [x] **S331** — `/inspect` opens a page listing every committed message at a glance. Any message drills down to the records about it (its own, each call's start and end, the commands those invoked, their approvals, and the context edits naming it), each as the log's own line, verbatim and untruncated except that a character a terminal would act on, or that draws as nothing, is shown spelled out, and a missing record or a damaged log is reported rather than rendered empty (after `F22`).
  - [x] **S818** — `/inspect` shows everything that happened: every step of the session and its agents in views for commands, problems, permissions, and cost and time, with search, the time and cost of each step, the request it came from with its exact body, and its records laid out or as they are stored (after `S331`). ([steps](../../../core/src/inspect/steps.rs), [page](../../../plugins/tui/src/browser.rs), [command](../../../plugins/commands/src/inspect.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [ ] **S332** — Allow `/inspect` to drop, summarize, or pin messages through context edits with prompt-size preview. ([spec](../../tech/inspect-editing.md))
  - [ ] **S333** — Keep pruning changes to the model view only, replaying identically and refusing required-event removal. ([spec](../../tech/inspect-editing.md))
- [ ] **F116 — Plan mode (deferred)**
  - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
- [ ] **F115 — Diff review (proposed)** (M16) (P3) (after `F125`)
  - [ ] **S296** — Provide a basic file-by-file diff review with accept and reject decisions, not an inline editor.
- [ ] **F185 — A calmer main view** (M12) (P2) ([design](../../DESIGN.md#layout))
  - [x] **S854** — Keep one cell clear at both edges and hold the conversation to `tui.max_width` columns in the middle of the terminal, 120 by default, with every screen a command opens at the full width.
  - [x] **S855** — Call models and providers by a display name wherever a person reads one, from the config, the catalog, or the ID, with the provider's before it only when two usable models read the same.
  - [x] **S856** — Say what needs the person on a line of its own above the status line, and that the microphone is on at the field's edge.
  - [x] **S857** — Close a turn with how it ended and how long it took, name the one command of a folded line, keep the question of a long answer in view, and show a running thought on one row unless `tui.thinking_verbosity` is `block`.
  - [x] **S858** — Draw a short list in the place of the prompt field, scroll past the end until one row is left, and size the completion list with `tui.max_completions`.
  - [x] **S859** — Show a tip in an empty conversation, from first steps to advanced ones and each once, unless `tui.tips` is off, and vary what an empty prompt asks with the time of day.
  - [ ] **S860** — Add the cost and the changed lines of a turn to its closing row (after `S552`).
  - [ ] **S861** — Put the `/btw` sidebar beside the conversation on a terminal of 130 columns or more.
- [ ] **F125 — Agent visibility** (M10) (P1) (after `F54`, `F136`) ([spec](../../tech/visibility.md))
  - [x] **S80** — Show what the last turn changed with `/diff`, and uncommitted, session, and branch changes as other views, and an agent's own worktree, file by file, without changing anything.
  - [x] **S551** — Comment on lines in `/diff` and send the comments to the prompt field, or open the file at a line in the editor.
  - [x] **S74** — Show what each session and model in the tree has spent with `/cost`, with limits and cache savings, giving no total and a link to the pricing docs when a model has no known price (after `F12` and `S468`).
  - [ ] **S552** — Show the tree's cost at the right edge of the title row, and the session's added and removed lines beside it, leaving out what is not known.
