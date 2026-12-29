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

- [ ] **F157 — `servo rpc`** (M14) (P3) (after `F136`, `F139`) ([ADR-0082](../../adr/0082-native-mac-app-over-servo-rpc.md), [spec](../../tech/rpc.md))
  - [x] **S717** — Serve a whole app over standard input and output with `servo rpc`: find, watch, open, and end sessions, ask about trust first, and pass each session's own messages on.
  - [x] **S718** — Make the conversation in the session's host, as blocks that every app draws, and hold the terminal to the same words with a test ([ADR-0138](../../adr/0138-the-terminal-keeps-drawing-from-events.md)).
  - [x] **S719** — Add what an app cannot read from files: full output, attached files, and startup warnings.
  - [x] **S720** — Offer config, a project's own included, providers, prompt history, usage, storage, and diagnosis over the same process.
  - [x] **S876** — List, find, read, and watch a workspace's files, keep the names of workspaces, make new ones, open chats, and make one a project, with nothing readable that an attachment could not name.
  - [x] **S877** — Take lines of a file with a message, as the owner saw them ([spec](../../tech/terminal-attachments.md#lines-of-a-file)).
  - [x] **S878** — Offer a session's records and requests, and voice input, to an app.
  - [x] **S880** — List and write the agent definitions of the owner and of a trusted project, say what the card about a session shows, set the budget of one session, fork one and bring a fork's changes over, export one, and read the changelog, for an app.
  - [x] **S965** — Say why a turn failed, try it again without a new message, tell whether an edited permission glob covers the command, and take an answer in the owner's own words to a question with choices, for an app.
  - [ ] **S981** — List, look at, approve, update, and remove Agent Plugins, and list, check, save, and sign in to MCP servers, for an app ([spec](../../tech/rpc.md#about-agent-plugins-and-mcp-servers)).
  - [x] **S721** — Generate Swift and TypeScript types from the schema, with a name for every event, block, and call, and compile and try them in CI.
- [ ] **F86 — Surface entry points** (M14) (P3) (after `F46`, `F66`)
  - [ ] **S269** — Route bare `servo` and `servo app` to their surfaces, reporting unavailable surfaces with fixes.
  - [ ] **S358** — Open the Mac app on the current folder with `servo app`, and say where to get it when there is none.
