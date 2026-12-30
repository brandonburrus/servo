---
type: Architecture Decision Record
title: "ADR-0152: An address that the owner gave is opened without a check"
description: fetch reads pages from Servo's own process, opens only the addresses that the owner typed or a search found without a permission check, and stays off the owner's network.
tags: [spec, adr, plugins, search]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-29T00:00:00Z" }
---

# ADR-0152: An address that the owner gave is opened without a check

**Status**: Accepted
**Date**: 2026-12-29
**Deciders**: @brandonburrus

## Context

The model reads a web page with `curl` today. It gets the HTML of a whole site, often hundreds of thousands of characters, or a
script that needs a browser. A page can also hold orders for the model, and an address can carry data away in its path or query.
In `manual` mode every `curl` is a question, also for the page that the owner just asked about.

## Decision

1. **`fetch` is a command of the `search` plugin** that turns one public page into Markdown. A long one is a file and a list of its
   headings.
2. **It runs in Servo's process, outside the sandbox**, so it keeps the limits itself: the session's network policy, only public
   addresses, and one `GET` without a sign-in.
3. **An address that the owner typed, or that a search found, needs no permission check.** The model did not make either up, so what
   it knows is not in them. The whole address has to match, and only typed text counts, not a file that a message mentions.
4. **Every other address is a command that acts**, checked by the mode in force. A move to another site is a new address.
   An owner who allows more than one call allows one site.
5. **A page that needs a browser may come through the owner's own search service**, with a line that says so.

## Alternatives considered

### Ask once for each site
- **Pros**: a familiar question, with fewer of them.
- **Cons**: a site that takes data in its address takes it from any of its pages, and one yes would cover them all.
- **Why rejected** as the rule: it asks about pages that can do no harm, and is silent about those that can. It stays as an answer that
  the owner can give.

### A second model that reads the page and answers a question about it
- **Pros**: few tokens in the conversation, and the page's orders reach another model.
- **Cons**: a request for each page, and an answer without the words that matter, such as the exact name of a setting.
- **Why rejected**: a file with a list of headings is as short, and loses nothing.

### A browser in Servo
- **Why rejected**: a large download, for the few pages that need one. The browser is
  [part of the Mac app](0112-the-browser-is-a-part-of-the-mac-app.md).

## Consequences

- **Easier**: a page that the owner names is read at once, in every mode.
- **Harder**: a new way out of Servo's process, whose limits are Servo's own code and not the sandbox's.
- An address that the owner pastes from somewhere else is opened too. Opening it says that it was read, and nothing more. With several of them, the order
  can say a little.
- The outside crate `htmd` and its parser, `html5ever`, are new in the build.

## Related

[Tech spec: Web pages](../tech/web-pages.md) · [Tech spec: Web search](../tech/web-search.md) · [Security](../SECURITY.md)
