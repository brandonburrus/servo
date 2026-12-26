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
  - [x] **S823** — `/changelog` opens a page with every release built into Servo, the headline of each change, its text beside it, and a search through all of them (after `S818`). ([page](../../../plugins/tui/src/changelog.rs), [notes](../../../cli/src/changelog.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [x] **S835** — A slash command's page takes actions: keys and a list of them for a row or the page, questions on the page with a field, choices, and a live preview, and a page that is shown anew while the person keeps their place, also when the session runs in another process (after `S818`). ([spec](../../tech/plugin-system.md#a-page-that-can-be-acted-on), [types](../../../sdk/src/page_actions.rs), [page](../../../plugins/tui/src/browser.rs), [tests](../../../testing/testkit/tests/connection/remote_commands.rs))
  - [x] **S836** — `/undo` shows which files going back to a restore point changes, and their lines, before it asks, and `/worktree` is a page of the repository's worktrees to go to, start a session in, create, and remove (after `S835`). ([`/undo`](../../tech/plugin-system.md#checkpoints-plugin), [`/worktree`](../../tech/surfaces.md#worktree-commands), [undo page](../../../plugins/checkpoints/src/undo/page.rs), [worktree page](../../../plugins/worktree/src/commands/screen.rs), [E2E](../../../testing/e2e/tests/tui/pages.rs))
  - [x] **S837** — Open `/permissions` as a page of the mode, the rules, the reviews, and the sandbox, on which the owner changes the mode and their own rules, makes a rule of a review, and checks a command without running it; `/sandbox` opens its last part (after `S830`, `S835`). ([spec](../../tech/permissions.md#modes), [page](../../../plugins/commands/src/permissions/screen.rs), [check](../../../core/src/permissions/explain.rs), [E2E](../../../testing/e2e/tests/tui/permissions.rs), [docs](../../../docs/content/latest/reference/slash-commands/permissions.mdx))
  - [x] **S838** — `/jobs` lists the session's commands beside the last lines of each log, opens a log that follows the command, and stops one after a question. Agents are left to `/agents` (after `S835`). ([spec](../../tech/plugin-system.md), [page](../../../plugins/jobs/src/page.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [x] **S858** — `/agents` lists the agents at work, those that ended, and the definitions to start one from, beside what each does, costs, and answered. Enter opens its conversation or asks for a task, and `x` stops it after a question (after `S835`). ([spec](../../tech/subagents.md#the-owners-side), [screen](../../../plugins/tui/src/agents.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [x] **S863** — `/plugin` and `/config` open pages: what each plugin adds, with turning it on or off and its settings, and every setting with what it does, its value, and its default, found by subject or a search and changed in place, in force at once (after `S818`, `S830`). ([settings](../../../core/src/config/settings.rs), [commands](../../../plugins/commands/src/config/page.rs), [E2E](../../../testing/e2e/tests/tui.rs))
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
