---
type: Architecture Decision Record
title: "ADR-0089: Provider APIs are built into core"
description: "Servo's own provider APIs live in core beside chat_completions and share its transport, redaction, and frozen encoders; a plugin can still add another."
tags: [spec, adr, providers]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0089: Provider APIs are built into core

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Supersedes**: [ADR-0004](0004-chat-completions-only-core.md)
**Amends**: [ADR-0063](0063-provider-apis-and-thinking.md) · [ADR-0064](0064-auto-refuses-first.md)
**Amended by**: [ADR-0106](0106-github-copilot-through-its-own-runtime.md)

## Context

ADR-0004 kept one provider in core and meant every other API to be a plugin. ADR-0063 planned four
more APIs in three plugins, and ADR-0064 planned `systemone` in another.

Building the first of them, `messages`, showed what a plugin would lack. Plugins may depend only on
the SDK, and the code that reads an event stream, sets the deadlines, reads `Retry-After`, and
removes credentials from errors is in core. Each plugin would carry a copy, or the SDK would
publish it. Rebuilding a sent request needs the encoder that wrote it, which only core has.

## Decision

1. **Every provider API that Servo ships is built into core**: `chat_completions`, `messages`, and
   the planned `responses`, `interactions`, `generate_content`, and `systemone`.
2. **They follow the rules `chat_completions` does.** They register through `Registry::provider`,
   share one transport, and keep every released encoder version so a stored request can be rebuilt.
3. **A plugin can still add an API** through the same trait. The local model provider (`F98`) stays
   a plugin, because it has to be removable.

## Alternatives Considered

### A plugin per vendor, sharing code through the SDK
- **Pros**: core stays smaller, and a vendor can be left out of a build.
- **Cons**: an HTTP client and its error handling become published MIT API, and each vendor adds a
  crate to version and publish.
- **Why rejected**: the owner chose core, so these APIs work as `chat_completions` does.

### A plugin per vendor, each with its own copy
- **Why rejected**: a fix to redaction would have to reach every copy.

## Consequences

- **Easier**: one copy of the security-sensitive transport code, no new crates, and
  `servo session inspect request` works for every API.
- **Harder**: core grows with each vendor's changes, which is why ADR-0004 refused this. The
  `Provider` trait keeps that growth out of the loop.

## Revisit When

- A vendor's API needs a large dependency or its own sign-in, such as Bedrock or Vertex (`F130`).

## Related

[Tech spec: Provider APIs](../tech/provider-apis.md) · [Tech spec: Providers](../tech/providers.md) · [Roadmap: F9](../ROADMAP.md)
