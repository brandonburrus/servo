---
type: Roadmap
title: "E7 Desktop App: delivered"
description: "Finished features and slices of the Desktop App epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# E7 — Desktop App: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e07-desktop.md](../open/e07-desktop.md)

- [x] **F65 — Session connection** (M9) (after `F4`) ([ADR-0062](../../adr/0062-a-session-has-its-own-host.md), [contract](../../tech/protocols.md#session-connection), [code](../../../core/src/connection.rs), [loopback suite](../../../testing/testkit/tests/connection.rs), [E2E](../../../testing/e2e/tests/connection.rs))
  - [x] **S180** — Expose session operations to clients in other processes over a private Unix socket, as JSON-RPC lines, with calls in both directions.
  - [x] **S181** — Compare one protocol number, and answer a client that differs with the host's version and what is running, so that it can only stop it.
  - [x] **S252** — Queue input for a session and return its turn ID, with files uploaded ahead of it. List what nobody has read, and take it back.
  - [x] **S253** — Interrupt the active turn; an idle session is unchanged.
  - [x] **S254** — Return the session at one moment without altering it: a page of its events, the reply and output in progress, open requests, and the queue. Older pages follow on request.
  - [x] **S255** — Replay committed events from the requested cursor and emit live event notifications without double delivery.
  - [x] **S256** — Apply an approval decision only to the named pending approval.
  - [x] **S257** — Route a registered slash command to the host and what it shows and asks to the client that typed it, without sending the command as a model turn.
  - [x] **S258** — Return the reconstructed body and verification status for the requested event.
  - [x] **S259** — Return the workspace prompt, tool definitions, and per-contribution sizes.
  - [x] **S260** — Verify every supported operation over the connection, including that another process is refused the session while clients are connected, and reattachment to the event stream after reconnect.
  - [x] **S168** — Drive a full session through the connection's types inside one process, beyond individual round trips.
- [x] **F67 — Visual session inspector** (M14) (P3) (after `F22`, `F157`) ([spec](../../tech/mac-app.md#the-inspector))
  - [x] **S184** — Show each step with its records, the prompt and context, and the exact request with whether it matches its hash ([code](../../../app/page/src/model/inspector.ts), [tests](../../../app/page/e2e/inspector.test.ts)).
  - [x] **S1125** — Say how much of the context the commands, skills, agents, workflows, and context files take, apart from the system prompt, in the menu of the context ring and for each request in the inspector and `/inspect`, and tell messages from the output of commands in the menu ([code](../../../sdk/src/protocol/context.rs), [tests](../../../sdk/src/protocol/context/tests.rs)).
  - [x] **S1126** — Show the parts of the context as one bar of colored segments and a row each, with its color, size, and share of the window, and MCP servers apart from the other commands ([code](../../../app/page/src/ui/Under.tsx), [tests](../../../app/page/e2e/inspector.test.ts)).
- [x] **F236 — Reflection, memory, and usage in the Mac app** (M17) (P3) (after `F68`, `F131`, `F194`) ([ADR-0180](../../adr/0180-an-accepted-suggestion-goes-to-a-branch-of-its-own.md), [spec](../../tech/mac-app.md#memory-reflection-and-usage)). The owner approved the mocks on 2027-01-01.
  - [x] **S1128** — Put an accepted suggestion on a branch beside the open checkout, take it back, and open its pull request, in the terminal and for apps ([code](../../../plugins/reflection/src/branch.rs), [pull request](../../../plugins/reflection/src/pull.rs), [tests](../../../plugins/reflection/src/accept/tests.rs)).
  - [x] **S1129** — Read and change the memories and suggestions of several projects over `servo rpc` ([memories](../../../cli/src/rpc/memories.rs), [reflection](../../../cli/src/rpc/reflection.rs), [tests](../../../cli/src/rpc/tests/reflection.rs)).
  - [x] **S1130** — The three pages and the button that opens them ([code](../../../app/page/src/ui/Reflection.tsx), [tests](../../../app/page/e2e/screens-learn.test.ts)).
