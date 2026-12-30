---
type: Architecture Decision Record
title: "ADR-0161: A command can come to a running session"
description: A command says whether it can be used now. A session takes in what came before each request, and one message tells the model, with no reload and no new system prompt.
tags: [spec, adr, core, plugins, sdk, browser]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0161: A command can come to a running session

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0142](0142-a-session-keeps-its-prompt-and-is-told-what-changed.md)

## Context

`browser` works only while the Mac app has the session open. A session fixed its commands when it started or reloaded, so one
that was started elsewhere had no `browser` in the app until the owner pressed a button that reloaded it. A reload reads the
config, the plugins, and every context file again to add one command, and it is the owner who has to do it.

## Decision

1. **A command can say that it is not there now**, with `Command::available`.
2. **A session asks before each request.** What came is hosted and put on the `PATH` of the shell that is already running.
3. **The model is told in one quiet message, after the owner's**, as [ADR-0142](0142-a-session-keeps-its-prompt-and-is-told-what-changed.md)
   does for a reload. The system prompt stays, and so does the provider's cache.
4. **It is the same when a command goes.** Nothing is said of one that went and came back between two requests.
5. **The owner is never asked to reload a session because something was added.**

## Alternatives Considered

- **Reload by itself when the app comes.** It is refused while a turn runs, applies edits to the config that nobody asked to
  apply, and can fail for reasons that have nothing to do with the browser.
- **Always name the command, and have it fail without the app.** Every session in a terminal would pay for a line about a command
  that cannot work there, and the model would try it.
- **Look for changed skills and context files before each request too.** [ADR-0101](0101-a-change-made-in-a-session-applies-at-once.md)
  turned that down, since a half-finished edit would reach a running session. An app that is connected is never half there.

## Consequences

- `available` is asked before every request, so it may not wait for anything.
- An agent does with the commands it was started with.
- An app that comes and goes while the model works leaves a message for each request that found it otherwise.

## Related

- [Agent loop](../tech/agent-loop.md#a-command-that-comes-and-goes), [browser](../tech/browser.md#which-sessions-have-it), `F164`, `F210`
