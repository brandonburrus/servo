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
  - [ ] **S581** — Show every running session and this project's saved ones with `/sessions`, `servo -s|--sessions`, and `servo session`, grouped by what needs the owner, with what each is doing, no model asked for it, and what finished unseen kept in view. `/resume` stays as a second name.
  - [ ] **S582** — Switch between sessions without stopping one or asking, and open the screen from plain `servo` when `tui.start` says so.
  - [ ] **S583** — Preview a session without changing it, and from there send it a message, answer its question, and approve its command, never with a part of the command out of view.
  - [ ] **S584** — Start a session in the background from the screen, in this folder or another.
- [ ] **F94 — Session preferences** (M11) (P2) (after `S40`, `F87`, `F92`)
  - [ ] **S301** — Set and read delivery mode per session, and show the effective values as read-only in the surface when they come from config, including `providers.<name>.models.<id>.default_reasoning_effort` (reasoning level switching itself ships with `F87`; there is no top-level `reasoning` root; flags and slash commands override per session).
  - [ ] **S302** — Report which session values changed and when they take effect.
- [ ] **F26 — Interactive inspection and controls** (M12) (P2) ([page](../../../plugins/tui/src/pager.rs), [prompt report](../../../core/src/session.rs), [inspection](../../../core/src/inspect.rs), [E2E](../../../testing/e2e/tests/tui.rs))
  - [x] **S71** — Show the rendered prompt and sizes through `/system-prompt` (after `F21`). It opens a page with the session's own prompt, exactly as the next request carries it, the size of each contribution and tool, and the budget warning when over; a hook's rewrite of one request is not in it.
  - [x] **S72** — Show background job state in the surface: an accent wedge spinner and `Background Job(s): N` in dim in the built-in above-right prompt adornment before the turn clock while jobs run (visible with the spinner turning while idle), keeping the total session clock visually last at the right edge; prompt adornments are a modular SDK contract in four above/below left/right slots, and `Esc` on an idle session with running jobs opens the force-stop question. ([view](../../../plugins/tui/src/view.rs), [test](../../../plugins/tui/src/view.rs))
  - [x] **S73** — Show the action and accept or cancel a scoped approval (after `F36`).
  - [x] **S228** — `/reload` rerenders the prompt for this session on demand and reports a refresh failure (after `S131`).
  - [ ] **S229** — Attach an image from the TUI, pasted or named by path, and show what will be submitted with the next turn (after `F14`).
  - [ ] **S330** — `/usage` shows the current session's totals and toggles to the aggregate (`S328`), naming the scope in view (after `F12`).
  - [x] **S331** — `/inspect` opens a page listing every committed message at a glance with its role, token size, source event, and the commands it ran. Any message drills down to the records about it (its own, each call's start and end, the commands those invoked, their approvals, and the context edits naming it), each as the log's own line, verbatim and untruncated except that a character a terminal would act on, or that draws as nothing, is shown spelled out, and a missing record or a damaged log is reported rather than rendered empty (after `F22`).
  - [ ] **S332** — From `/inspect`, select messages to drop, summarize, or pin through the existing context edits (after `F10`), and preview the resulting prompt size before applying; the view states that pruning changes the model view, not the stored log.
  - [ ] **S333** — Keep originals intact: pruning changes only the model view, survives replay identically, and is refused when it would remove an event the current turn depends on.
- [ ] **F116 — Plan mode (deferred)**
  - [ ] **S82** — Evaluate a no-write planning flow after defining its execution-policy boundary.
- [ ] **F115 — Diff review (proposed)** (M14) (P3) (after `F125`)
  - [ ] **S296** — Review the pending diff file by file with accept, reject, and an explicit indication of what stays uncommitted; a base phase, not an inline editor.
- [ ] **F93 — Keybindings** (M12) (P2) ([keymap](../../../plugins/tui/src/keymap.rs), [loader and writer](../../../plugins/tui/src/keymap_file.rs), [screen](../../../plugins/tui/src/keybinds.rs), [docs](../../../docs/content/latest/reference/configuration/keybinds.mdx))
  - [x] **S412** — `/keybinds [filter]` opens a screen between the title and the status row that lists every binding the surface has, in the status row's order: the keys that run each action, the context they work in (`prompt`, `transcript`, `completion`, `picker`, `approval`, `aside`, `force_stop`), the action, and `Fixed` on the ones that cannot move. Typing narrows the list to the rows that hold every word typed in a key (as `Ctrl+B` or `ctrl+b`), the context, the action id, or the label, and the optional argument starts it narrowed. Enter on a row waits for the next key and gives the action that key alone, replacing the keys it had; a key the file loader would refuse is refused with its reason, and a key another action of the same conflict set already runs is named with that action and asked about (Enter moves it, Esc keeps it) instead of being swapped. Ctrl+R puts a row back on its default keys and drops its entry, and refuses while another action holds one of them. Every change is written at once to `~/.servo/keybinds.json` (`$SERVO_HOME/keybinds.json` when set) through a JSONC edit that keeps comments, other entries, their order, and a byte-order mark, leaving an entry only for an action off its defaults; a file that is not valid JSONC is left untouched and the screen says why. The file is read back through the loader, and the keys the surface answers and the status-row hints change on the next keypress with no restart; the file is otherwise still read once at startup. Only the terminal surface has the screen: it intercepts the command by name, and `FrontendServices` is unchanged. ([spec](../../tech/surfaces.md#tui-keymap))
  - [x] **S299** — Load user keybinding overrides from `~/.servo/keybinds.json` (`$SERVO_HOME/keybinds.json` when set) once at startup, before the startup question, for the actions the surface answers in seven contexts: `prompt`, `transcript`, `completion`, `picker`, `approval`, `aside`, and `force_stop`. An entry replaces an action's keys and `[]` leaves it with none; what the file does not name keeps its defaults. The keys that interrupt, cancel, close, choose, deny, and force-stop are fixed, `Esc` and `Ctrl+C` belong to no other action, and a plain character cannot be bound where a line is typed (it may be bound in `picker`, `aside`, and `force_stop`). A syntax error, an unknown or fixed name, an unusable key, or a conflict is a startup warning naming both sides and never stops the surface. The status-row hints and the top-edge key lines of the picker, aside box, and force-stop question are read from the live keymap, so they follow a moved key; the aside box and force-stop question are modal and consume unbound keys. There is no keybinds config key or project keybind file. ([spec](../../tech/surfaces.md#tui-keymap))
  - [ ] **S300** — Offer vim-style modal editing in the prompt field.
- [ ] **F125 — Agent visibility** (M10) (P1) (after `F54`) ([spec](../../tech/visibility.md))
  - [ ] **S80** — Show what the last turn changed with `/diff`, and uncommitted, session, and branch changes as other views, file by file, without changing anything.
  - [ ] **S551** — Comment on lines in `/diff` and send the comments to the prompt field, or open the file at a line in the editor.
  - [ ] **S74** — Show what each session and model in the tree has spent with `/cost`, with limits and cache savings, giving no total and a link to the pricing docs when a model has no known price (after `F12` and `S468`).
  - [ ] **S552** — Show the tree's cost at the right edge of the title row, and the session's added and removed lines beside it, leaving out what is not known.
  - [ ] **S523** — Notify the owner through the terminal, or the bell, when a session or an agent needs an answer or a turn fails, only while the terminal is not in front.
  - [ ] **S522** — Notify the owner when a long turn or the last running agent ends, under the same rule.
- [ ] **F128 — Voice input** (M12) (P2) ([ADR-0055](../../adr/0055-local-voice-input.md), [spec](../../tech/voice.md))
  - [ ] **S533** — Choose the runtime by a trial that measures delay, memory, download size, accuracy on coding prompts, and the static Linux build.
  - [ ] **S189** — Transcribe voice into editable input without silently sending it, with a key that toggles or, by config, is held.
  - [ ] **S531** — Choose the model from `voice.language`: `en` by default, or a locale or `auto` for the multilingual model.
  - [ ] **S532** — Download the model on first use after the owner agrees, check it against a hash fixed in the build, and run it in a process of its own that ends when idle.
