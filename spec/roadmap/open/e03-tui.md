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
  - [ ] **S581** — Show every running session and this project's saved ones with `/sessions`, `servo -s|--sessions [--cwd DIR]`, and `servo session`, grouped by what needs the owner, with what each is doing, no model asked for it, and what finished unseen kept in view. Typing filters by title and folder, until `S284` searches everything. `/resume` stays as a second name.
  - [ ] **S582** — Switch to a session chosen in the screen, open the screen from plain `servo` when `tui.start` says so, and bring unsent text back with its session after any switch.
  - [ ] **S583** — Preview a session without changing it, and from there send it a message, answer its question, and approve its command, never with a part of the command out of view.
  - [ ] **S584** — Start a session in the background from the screen, in this folder or another.
- [ ] **F94 — Session preferences** (M11) (P2) (after `F87`, `F92`) ([spec](../../tech/session-preferences.md))
  - [ ] **S301** — Say where the effective model, reasoning effort, and delivery come from, read-only when that is configuration.
  - [ ] **S302** — Report which session values changed and when they take effect.
- [ ] **F26 — Interactive inspection and controls** (M12) (P2) ([page](../../../plugins/tui/src/pager.rs), [prompt report](../../../core/src/session.rs), [inspection](../../../core/src/inspect.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [x] **S71** — Show the rendered prompt and sizes through `/system-prompt` (after `F21`). It opens a page with the session's own prompt, exactly as the next request carries it, the size of each contribution and tool, and the budget warning when over; a hook's rewrite of one request is not in it.
  - [x] **S72** — Show background job state in a prompt adornment while running and offer force-stop when idle. ([view](../../../plugins/tui/src/view.rs), [test](../../../plugins/tui/src/view.rs))
  - [x] **S73** — Show the action and accept or cancel a scoped approval (after `F36`).
  - [x] **S228** — `/reload` rerenders the prompt for this session on demand and reports a refresh failure (after `S131`).
  - [ ] **S229** — Attach an image, a PDF, or a recording from the TUI, from the clipboard, a pasted path, or an `@` mention, and show what will be submitted with the next turn (after `F14`). ([spec](../../tech/terminal-attachments.md))
  - [ ] **S330** — `/usage` shows the current session's totals and toggles to the aggregate (`S328`), naming the scope in view (after `F12`).
  - [x] **S331** — `/inspect` opens a page listing every committed message at a glance with its role, token size, source event, and the commands it ran. Any message drills down to the records about it (its own, each call's start and end, the commands those invoked, their approvals, and the context edits naming it), each as the log's own line, verbatim and untruncated except that a character a terminal would act on, or that draws as nothing, is shown spelled out, and a missing record or a damaged log is reported rather than rendered empty (after `F22`).
  - [ ] **S332** — Allow `/inspect` to drop, summarize, or pin messages through context edits with prompt-size preview. ([spec](../../tech/inspect-editing.md))
  - [ ] **S333** — Keep pruning changes to the model view only, replaying identically and refusing required-event removal. ([spec](../../tech/inspect-editing.md))
- [ ] **F116 — Plan mode (deferred)**
  - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
- [ ] **F115 — Diff review (proposed)** (M16) (P3) (after `F125`)
  - [ ] **S296** — Provide a basic file-by-file diff review with accept and reject decisions, not an inline editor.
- [ ] **F93 — Keybindings** (M12) (P2) ([keymap](../../../plugins/tui/src/keymap.rs), [loader and writer](../../../plugins/tui/src/keymap_file.rs), [screen](../../../plugins/tui/src/keybinds.rs), [docs](../../../docs/content/latest/reference/configuration/keybinds.mdx))
  - [x] **S412** — `/keybinds [filter]` lists and lets the owner edit user keybinds, persisting changes to `~/.servo/keybinds.json` while keeping fixed keys safe. ([spec](../../tech/surfaces.md#tui-keymap))
  - [x] **S299** — Load user keybinding overrides once at startup, validating conflicts and refreshing key hints live without stopping on bad files. ([spec](../../tech/surfaces.md#tui-keymap))
  - [ ] **S300** — Offer vim-style modal editing in the prompt field. ([spec](../../tech/vim-editing.md))
- [ ] **F155 — Configurable title and status rows** (M12) (P3) ([spec](../../tech/title-and-status-rows.md))
  - [ ] **S706** — Lay out the title row and the status row from `tui.components.titleline` and `tui.components.statusline`, each with `left`, `center`, and `right` lists of named components, with today's rows as the default.
  - [ ] **S707** — Add the `title`, `session`, `context`, `sandbox`, and `jobs` components, and `mode` once `S300` has shipped, each drawing nothing when it has nothing to show.
  - [ ] **S708** — Run a program as a component, given the session's state as JSON, run when that changes or on a timer and never while a frame is drawn, and show the one line it prints with its colours mapped to the theme.
  - [ ] **S709** — Hand a whole row to one program with `command`, and refuse that beside the lists.
  - [ ] **S710** — Let a trusted project arrange built-in components, and refuse an entry that names a program anywhere but in user config.
- [ ] **F154 — Notifications** (M9) (P1) (after `F54`) ([spec](../../tech/visibility.md#notifications))
  - [ ] **S523** — Notify the owner through the terminal, or the bell, when a session or an agent needs an answer or a turn fails, only while the terminal is not in front.
  - [ ] **S522** — Notify the owner when a long turn or the last running agent ends, under the same rule.
- [ ] **F125 — Agent visibility** (M10) (P1) (after `F54`, `F136`) ([spec](../../tech/visibility.md))
  - [ ] **S80** — Show what the last turn changed with `/diff`, and uncommitted, session, and branch changes as other views, file by file, without changing anything.
  - [ ] **S551** — Comment on lines in `/diff` and send the comments to the prompt field, or open the file at a line in the editor.
  - [ ] **S74** — Show what each session and model in the tree has spent with `/cost`, with limits and cache savings, giving no total and a link to the pricing docs when a model has no known price (after `F12` and `S468`).
  - [ ] **S552** — Show the tree's cost at the right edge of the title row, and the session's added and removed lines beside it, leaving out what is not known.
- [ ] **F128 — Voice input** (M12) (P2) ([ADR-0055](../../adr/0055-local-voice-input.md), [spec](../../tech/voice.md))
  - [ ] **S533** — Choose the runtime by a trial that measures delay, memory, download size, accuracy on coding prompts, and the static Linux build.
  - [ ] **S189** — Transcribe voice into editable input without silently sending it, with a key that toggles or, by config, is held.
  - [ ] **S531** — Choose the model from `voice.language`: `en` by default, or a locale or `auto` for the multilingual model.
  - [ ] **S532** — Download the model on first use after the owner agrees, check it against a hash fixed in the build, and run it in a process of its own that ends when idle.
