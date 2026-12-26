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
  - [x] **S835** — A slash command's page takes actions: keys and a list of them for a row or the page, questions on the page with a field, choices, and a live preview, and a page that is shown anew while the person keeps their place, also when the session runs in another process (after `S818`). ([spec](../../tech/plugin-system.md#a-page-that-can-be-acted-on), [types](../../../sdk/src/page_actions.rs), [page](../../../plugins/tui/src/browser.rs), [tests](../../../testing/testkit/tests/connection/remote_commands.rs))
  - [x] **S837** — `/agents` lists the agents at work, those that ended, and the definitions to start one from, beside what each does, costs, and answered. Enter opens its conversation or asks for a task, and `x` stops it after a question (after `S835`). ([spec](../../tech/subagents.md#the-owners-side), [screen](../../../plugins/tui/src/agents.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [x] **S838** — `/jobs` lists the session's commands beside the last lines of each log, opens a log that follows the command, and stops one after a question. Agents are left to `/agents` (after `S835`). ([spec](../../tech/plugin-system.md), [page](../../../plugins/jobs/src/page.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [ ] **S332** — Allow `/inspect` to drop, summarize, or pin messages through context edits with prompt-size preview. ([spec](../../tech/inspect-editing.md))
  - [ ] **S333** — Keep pruning changes to the model view only, replaying identically and refusing required-event removal. ([spec](../../tech/inspect-editing.md))
- [ ] **F116 — Plan mode (deferred)**
  - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
- [ ] **F115 — Diff review (proposed)** (M16) (P3) (after `F125`)
  - [ ] **S296** — Provide a basic file-by-file diff review with accept and reject decisions, not an inline editor.
- [ ] **F155 — Configurable title and status rows** (M12) (P3) ([spec](../../tech/title-and-status-rows.md))
  - [ ] **S706** — Lay out the title row and the status row from `tui.components.titleline` and `tui.components.statusline`, each with `left`, `center`, and `right` lists of named components, with today's rows as the default.
  - [ ] **S707** — Add the `title`, `session`, `context`, `sandbox`, `jobs`, and `mode` components, each drawing nothing when it has nothing to show.
  - [ ] **S708** — Run a program as a component, given the session's state as JSON, run when that changes or on a timer and never while a frame is drawn, and show the one line it prints with its colours mapped to the theme.
  - [ ] **S709** — Hand a whole row to one program with `command`, and refuse that beside the lists.
  - [ ] **S710** — Let a trusted project arrange built-in components, and refuse an entry that names a program anywhere but in user config.
- [ ] **F125 — Agent visibility** (M10) (P1) (after `F54`, `F136`) ([spec](../../tech/visibility.md))
  - [x] **S80** — Show what the last turn changed with `/diff`, and uncommitted, session, and branch changes as other views, and an agent's own worktree, file by file, without changing anything.
  - [ ] **S551** — Comment on lines in `/diff` and send the comments to the prompt field, or open the file at a line in the editor.
  - [ ] **S74** — Show what each session and model in the tree has spent with `/cost`, with limits and cache savings, giving no total and a link to the pricing docs when a model has no known price (after `F12` and `S468`).
  - [ ] **S552** — Show the tree's cost at the right edge of the title row, and the session's added and removed lines beside it, leaving out what is not known.
