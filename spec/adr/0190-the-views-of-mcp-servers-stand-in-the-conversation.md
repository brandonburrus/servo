---
type: Architecture Decision Record
title: "ADR-0190: The views of MCP servers stand in the conversation"
description: A page that comes with a tool of an MCP server is shown where the tool was called, belongs to the mcp plugin, and reaches the sites the owner allowed for its server.
tags: [spec, adr, mcp, desktop, web, security]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0190: The views of MCP servers stand in the conversation

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0085](0085-pages-and-panels-share-one-locked-frame.md)

## Context

[ADR-0085](0085-pages-and-panels-share-one-locked-frame.md) had the pages of MCP servers be panels beside the conversation, in the frame of all other
pages, with one set of messages for all. The standard has settled since (MCP Apps, `2026-01-26`): a page belongs to one call of a tool, and it is made
to stand where that call is. Such pages often load a library or data from sites, which the frame of a canvas never lets them.

## Decision

1. **A view stands in the conversation**, where its tool was called, and is no canvas. The owner can pin it above the message field, and the model is told.
2. **The `mcp` plugin keeps views** and gives the app what it needs, through a part of its own in the connection (`mcp_view`).
3. **A view speaks the standard's messages**, straight to the page around it, and none of Servo's own.
4. **What its buttons do is a command line** like the model's own, `mcp-<server> <tool> --json '…'`, so the rules, the modes, the reviewer, and the hooks
   decide it as they are. The question names the view.
5. **Its frame has a policy for its sites**, made from an address that the app and `servo web` check. The app asks the owner about the sites that
   the server declares, once for the server as it is configured.

## Alternatives Considered

- **Tabs beside the conversation**, as for canvases. One place for all pages. They would take the panel from what the owner has open there, and lose which call they
  belong to.
- **Views as canvases of a third kind.** Less to build. A canvas has a name, versions, and a command of the model's, and a view has none of them.
- **A way of its own for calls from a view**, past the commands. It would need each rule, mode, hook, and question a second time.
- **No sites, as for canvases.** Most views that exist load something, and would stay blank.

## Consequences

- A view can send what it shows to a site that the owner allowed for its server. The server itself can do that as well.
- In the web interface the owner's browser makes those connections, so a name that leads into their network is not refused there.
- The terminal shows no views. A tool's ordinary answer is all there is.

## Related

[Canvases](../tech/canvases.md#views-of-mcp-servers) · [MCP](../tech/mcp.md) · `F165` · `S747`
