---
type: Architecture Decision Record
title: "ADR-0118: A tool's parameters keep the order they are declared in"
description: The bash parameters reach a model in their declared order, and its earlier calls in the order it wrote them, while every other JSON object is still sorted.
tags: [spec, adr, providers]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0118: A tool's parameters keep the order they are declared in

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0106](0106-github-copilot-through-its-own-runtime.md)

## Context

A model tends to write a call's arguments in the order the schema lists them in. The owner wants `description` first, so that a person can
read what a long command does while the model still writes it. Every encoder sorted every object, so each model saw `command` first
whatever the schema said. The Messages and Google APIs also got the model's own earlier calls sorted, which showed it the same order again.

## Decision

1. **A tool's schema goes out in the order it is declared in**, on every provider API, nested objects and strict mode's `required` list
   included.
2. **The arguments of earlier calls go out in the order the model wrote them.** Three APIs take them as an object, and the others as text.
3. **Everything else is still sorted**, so the bytes depend on the request alone.
4. **`serde_json`'s `preserve_order` is on by choice.** It came with a dependency before, and the order must not go when that dependency does.
5. **Each API gets a new encoder version**, since released ones never change. Every request cites the tool list it was sent with, because
   the text of the built-in one now changes with a release and with `bash.default_timeout_s`. A record that cites none is replayed with the
   schema that such requests had.

## Alternatives Considered

- **Shorter names that sort into the wanted order**, such as `cmd` and `desc`. They save no tokens, and sorting puts `cmd` first.
- **Write the whole body in insertion order.** A params map or an `extra_body` would then decide the bytes, and one setting written in
  another order would lose the provider's cache.
- **Ask for the order in the description.** It costs tokens in every request, against an order the model can see.

## Consequences

- Thinking that an API ties to the request's exact bytes is left out once, when a session goes on in a newer Servo.
- A hook that lists a tool's parameters in another order changes what the model sees, and the request's hash.

## Related

- [Providers](../tech/providers.md)
- [Bash tool](../tech/agent-loop.md#bash-tool)
