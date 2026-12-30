---
type: Architecture Decision Record
title: "ADR-0129: Web search starts as a keyless trial, and halts the session when the trial ends"
description: Search uses Exa without a key until its limit is reached. The session then halts until the owner sets up a service or continues without search.
tags: [spec, adr, plugins, search]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0129: Web search starts as a keyless trial, and halts the session when the trial ends

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0035](0035-owner-questions.md)

## Context

Servo cannot search the web. Good search needs a service, and most need an account. Exa answers without one, but its limit is low and not published: in a test it
allowed two searches in a row, and it was still refusing 20 minutes after a refusal. A model that researches something often needs more than that.

A command that fails is a small thing in a transcript. The model goes on, and may answer from memory.

## Decision

1. **`search` is a command of a plugin, and Servo sends the request.** It works with every model provider, and the owner's permissions apply to it.
2. **Keyless Exa is the default, as a trial.** The owner agrees before the first query is sent.
3. **When the trial's limit is reached, the session halts.** The command stays open and asks the owner, who sets up a service or continues without search.
4. **With a service, the search that was refused runs with it**, and the model is not told of the halt. **Without one, search is over for the session**, and
   the model gets an error that says so.
5. **Servo never changes the service by itself.**
6. **A plugin's command may ask the owner for a secret, and may ask from an agent.** The secret reaches the command and never the model. ADR-0035 kept both out, because it had only
   questions that the model writes.

## Alternatives Considered

- **Tell the model that the limit was reached, and go on.** The owner would learn of it only by reading the transcript. Rejected by the owner.
- **Wait and try again.** The time is not known, and 20 minutes were not enough.
- **Fall back to another keyless service.** It would send queries to a company that the owner did not choose. Their limits are not published either.
- **No default, and ask for a service first.** Nobody could try search without an account.
- **Use the search of the model's provider.** It works for some models only, and outside `bash` and the owner's permissions.
- **Connect a search service as an MCP server.** This works today. It has no default, and the model would see the service's own words at the limit, which tell it to pass on setup steps.

## Consequences

- Search needs no setup, and most people who use it will meet the halt early.
- A turn can wait for the owner in the middle of research, as it does for a permission.
- The default depends on one company's free offer, which can end. The other strategies do not depend on it.
- Exa's terms do not settle whether a program may use the free address by default. The owner decided on 2026-12-30 to use it without asking, since Servo offers it as a trial next to Exa with a key.

## Related

- [Web search](../tech/web-search.md)
