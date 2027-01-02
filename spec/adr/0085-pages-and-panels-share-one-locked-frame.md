---
type: Architecture Decision Record
title: "ADR-0085: Pages and panels share one locked frame and one set of messages"
description: A page the model writes and a panel from a plugin run in the same closed frame, speak MCP Apps, reach no site without the owner's yes, and start no turn.
tags: [spec, adr, desktop, web, plugins, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0085: Pages and panels share one locked frame and one set of messages

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amended by**: [ADR-0182](0182-a-plugin-s-canvas-is-a-page-with-actions.md), [ADR-0190](0190-the-views-of-mcp-servers-stand-in-the-conversation.md)
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0054](0054-command-permissions.md)

## Context

A canvas shows a page beside the conversation. Two kinds of it come from code that the owner did not write: pages that the
model makes, and panels that belong to an MCP server or a plugin. Such a page can hold the owner's code, can be written by
a model that a web page has misled, and runs scripts that can press its own buttons.

In the app that Servo learns from here, every canvas is served by a program with all of the owner's rights, and what is
clicked in it speaks as the owner. Meanwhile [MCP Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)
has become the standard for pages that come with a tool, and several coding agents show them.

## Decision

1. **A page is only a page.** One HTML file, with no program behind it, in a frame that reaches nothing.
2. **Every site is asked about**, for one page at a time.
3. **What a page says waits at the owner's message field**, marked as the page's. It starts no turn. The model can read a
   page by itself, and what it reads is marked as well.
4. **Panels run in the same frame and speak MCP Apps.** A call to a tool from a panel passes the permission check as if the
   model had made it.
5. **A plugin's own panel speaks the same messages and a few more**: to its plugin, to events, to data that it keeps, and to
   sessions. Calls to its own plugin are not asked about. Acting on sessions is approved once for each plugin, and gives
   it no looser mode than the session that it is in.
6. **Such a panel runs only scripts that came with the plugin.**

## Alternatives Considered

- **Only MCP Apps.** One contract, and no more work. A plugin could not follow a session or act on it. The owner wanted more.
- **Only a format of Servo's own.** Free to change, and no existing panel would work.
- **Two formats side by side.** Each would be simpler alone. Two frames and two sets of messages would have to be kept
  safe and stable.
- **Libraries that come with Servo** in place of asking about sites. Most charts would then need no question. The owner
  preferred to be asked.
- **Clicks that go to the model at once.** Faster, and a page could start turns and spend money.

## Consequences

- Panels of existing MCP servers work, in the Mac app and on the web.
- A click takes one more key press before the model hears of it.
- In the web interface the owner's browser is the frame. It cannot turn off direct connections and connections ahead of
  time completely, so a page made to steal can still get a little out there. In the Mac app both were closed when tried.
- Servo follows a standard that still changes. It supports the version of 2026-01-26 and says so in the handshake.
- A plugin whose panel turns data into scripts would give away its rights. The policy of the frame stops the ordinary ways.

## Revisit When

- MCP Apps has a new stable version, or guidance for native apps.
- Browsers let a site turn off WebRTC in a frame.
- Owners allow the same few sites for every page.

## Related

[ADR-0054](0054-command-permissions.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0086](0086-a-browser-the-model-drives-asks-for-each-site.md)
