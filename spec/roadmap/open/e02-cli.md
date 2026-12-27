---
type: Roadmap
title: "E2 CLI: open"
description: "Unfinished features and slices of the CLI epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E2 — CLI: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e02-cli.md](../delivered/e02-cli.md)

- [ ] **F174 — Hooks outside a session** (M12) (P3) (after `F170`) ([spec](../../tech/surfaces.md#cli-surface))
  - [ ] **S795** — Run `worktree_remove` hooks for `servo worktree rm`, which refuses while one is configured, by giving hooks a way to run without a session (contract open).
- [ ] **F23 — Session library** (M12) (P2) (after `F19`, `F37`, `F139`) ([spec](../../tech/session-library.md))
  - [ ] **S284** — Search titles, what the owner typed, replies, and commands in every project, with `servo session search` and by typing in `/sessions`, and open a session at the match, with no index.
  - [ ] **S580** — Recall a prompt from any session with `Ctrl+R`, into the field and never sent.
  - [ ] **S60** — Export a session as Markdown, or as its events with `--json`, without changing it, with the secrets Servo knows removed.
  - [ ] **S61** — Archive a session with its agents, hiding it from lists until it is used again.
  - [ ] **S283** — Delete a session and its agents for good with `servo session rm`, after a yes or no that names what is lost, keeping any worktree or branch that holds something, and finishing after a crash. Automatic trimming is defined separately by `F135`.
- [ ] **F135 — Storage and memory limits** (M12) (P2) ([ADR-0061](../../adr/0061-storage-is-trimmed-before-sessions.md), [spec](../../tech/storage.md))
  - [ ] **S443** — Keep stored sessions under `session.storage.limit`, `16GiB` by default, by trimming the extras the owner allows from the least recently used sessions, deleting whole sessions only when set to, and never touching one that is open or kept.
  - [x] **S566** — Trim the extras of a session unused for 30 days, a number the owner can change, and say what was removed.
  - [x] **S567** — Show what is stored by kind and trim it on request with `servo storage` and `/storage`, with worktrees listed apart, and protect a session with `/sessions keep`.
  - [x] **S568** — Limit an open session's own extras, empty temporary folders, cap every log, stop writing extras while the disk is nearly full, and store only what differs in a changed request.
  - [ ] **S569** — Hold memory to fixed bounds in long sessions and with many agents, and measure it.
- [ ] **F100 — Local automations** (M15) (P3) (after `F136`, `F91`, `F38`) ([ADR-0083](../../adr/0083-automations-run-from-a-small-service.md), [ADR-0104](../../adr/0104-an-automation-can-use-auto.md), [spec](../../tech/automations.md))
  - [ ] **S337** — Define an automation as one file in the owner's Servo home, with what starts it, where it goes, its limits, and the task.
  - [ ] **S338** — Start runs at repeated times or once, from a small service that is there only while an automation is on, and make up for missed times once.
  - [ ] **S732** — Start a run for each new item that a check finds: a script, GitHub, a branch, files, or a session that ends.
  - [ ] **S733** — Send a run to a new session or to one that goes on, or let a small model choose with `dispatch` among the automation's own.
  - [ ] **S340** — Hold every run to the owner's rules and to limits for a run and a day, and wait or refuse when it asks, as the automation says.
  - [ ] **S734** — Let the model propose an automation that the owner sees whole and turns on, and turn one off when its content changes.
  - [ ] **S339** — Add `servo automation` and `/automation`, with a log of every item, where it went, how it ended, and what it cost.
  - [ ] **S779** — Run an automation's check once with `servo automation test`, showing what it finds, starting nothing, and marking nothing as seen.
  - [ ] **S848** — Let a plugin ask its host for sessions (`RunHost`), send a message with its own `RunTerms`, and run a check script in a sandbox that reads only what it is given (`ReadScope`). Python and Node are tried in a prototype first. The other slices build on this one.
  - [ ] **S849** — Send a check that fails on a run's own commit back to the session that made it, with two more tries for each branch, and then tell the owner.
  - [ ] **S850** — Let an automation use the permission mode `auto` when its file says so, and give the reviewer only what the owner said for that run, with the fact that something from outside started it.
- [ ] **F157 — `servo rpc`** (M14) (P3) (after `F136`, `F139`) ([ADR-0082](../../adr/0082-native-mac-app-over-servo-rpc.md), [spec](../../tech/rpc.md))
  - [ ] **S717** — Serve a whole app over standard input and output with `servo rpc`: find, watch, open, and end sessions, ask about trust first, and pass each session's own messages on.
  - [ ] **S718** — Make the conversation in the session's host, as blocks that every surface draws, and use them in the terminal.
  - [ ] **S719** — Add what an app cannot read from files: completion of files and arguments, full output, attached files, progress, and startup warnings.
  - [ ] **S720** — Offer config, a project's own included, providers, prompt history, usage, storage, and diagnosis over the same process.
  - [ ] **S876** — List, find, read, and watch a workspace's files, keep the names of workspaces, make new ones, say the pull request of each branch, open chats, and make one a project, with nothing readable that an attachment could not name.
  - [ ] **S877** — Take lines of a file with a message, as the owner saw them ([spec](../../tech/terminal-attachments.md#lines-of-a-file)).
  - [ ] **S878** — Offer a session's records and requests, and voice input, to an app.
  - [ ] **S880** — List and write the agent definitions of the owner and of a trusted project, say what the card about a session shows, set the budget of one session, fork one and bring a fork's changes over, export one, and read the changelog, for an app.
  - [ ] **S721** — Name every event, block, and call in the schema, and generate Swift and TypeScript types from it.
- [ ] **F86 — Surface entry points** (M14) (P3) (after `F46`, `F66`)
  - [ ] **S269** — Route bare `servo` and `servo app` to their surfaces, reporting unavailable surfaces with fixes.
  - [ ] **S358** — Open the Mac app on the current folder with `servo app`, and say where to get it when there is none.
