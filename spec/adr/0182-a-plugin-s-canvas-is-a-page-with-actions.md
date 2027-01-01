---
type: Architecture Decision Record
title: "ADR-0182: A plugin's canvas is a page with actions"
description: A plugin brings a page and named actions. The page calls them without a question, the model runs them as a command, and the views of MCP servers stand in the conversation instead of in tabs.
tags: [spec, adr, plugin, desktop, web, security]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0182: A plugin's canvas is a page with actions

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0085](0085-pages-and-panels-share-one-locked-frame.md)
**Amended by**: [ADR-0184](0184-the-page-of-a-plugin-s-server-comes-through-a-gate.md)

## Context

[ADR-0085](0085-pages-and-panels-share-one-locked-frame.md) had two sorts of page that come with code, both called a panel: those of MCP
servers and those of plugins. Both were to speak MCP Apps, and a plugin's had more messages, for events, data, and sessions, each a
power that the plugin names and the owner approves. The model had no part in a panel, only its text.

Since then a plugin can be [a program beside its session](0181-a-plugin-from-outside-is-a-program-beside-its-session.md), which already
follows the session, keeps data, and starts agents. The owner asked for canvases to be defined with the same SDK and as in the Copilot
SDK, and decided that the views of MCP servers go into the conversation.

## Decision

1. **A plugin's canvas is a page, an `open`, and named actions**, each with a schema for its input. There are no powers: what the page
   needs of the session, its plugin does.
2. **The page and the model use the same actions.** From the page nobody is asked, as before. From the model each is a line of the
   `canvas` command, which the permission rules decide, unless the action only reads.
3. **One `canvas` command** serves the pages that the model writes and the canvases of all plugins, so a canvas adds nothing to the
   prompt. It is there only while an app shows canvases.
4. **The page is one that came with the plugin**, read when its program starts.
5. **The views of MCP servers** keep what ADR-0085 says of their calls, and stand in the conversation. "Panel" is no longer a name for
   either.

The locked frame, the question for each site, and that a page starts no turn stay as they are.

## Alternatives Considered

- **MCP Apps for both.** One set of messages. A plugin would have to act as a server with resources and a handshake to show one page, and
  the actions would be tools with two audiences.
- **A command for each canvas.** Shorter to type. Each would take a line in the prompt of every session, also for a canvas that nobody
  opens.
- **Only pages that the plugin serves**, as in Copilot, from a port of its own. Such a page can load anything and needs no bundle. The
  frame then has to let it reach that port, which every other program on the computer reaches too. It is to come as a second way, for
  canvases that are brought over.
- **Asking the owner about the page's calls.** A click would bring a question for what the click just said. A page that clicks by itself
  has only scripts of the plugin, which needs no page to do the same.

## Consequences

- A board, a form, or a chart with buttons is one file of TypeScript and one of HTML.
- What a page shows from outside is the plugin's risk, so the frame runs no script but the plugin's own.
- A plugin in Rust has the same through `Canvas` and `CanvasLink::offer`.

## Related

[Canvases](../tech/canvases.md#the-canvas-of-a-plugin) · [Protocol](../tech/protocols.md#external-plugin-protocol) · `F53` · `F68` · `F165`
