---
type: Architecture Decision Record
title: "ADR-0102: A configured hook can give the model text and keep a turn going"
description: Configured hooks may return text that the model reads as a named hook's, and a new pre_turn_end event may refuse the end of a turn up to five times.
tags: [spec, adr, plugins, hooks]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0102: A configured hook can give the model text and keep a turn going

**Status**: Accepted
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0003](0003-fixed-loop-drivable-sessions.md) · [ADR-0040](0040-user-hooks-and-mcp-elicitation.md)

## Context

A configured hook can observe, or refuse something ([ADR-0040](0040-user-hooks-and-mcp-elicitation.md)). It cannot tell the
model anything, except as the reason of a refusal, and it cannot say that the work is not done. Both are common uses of hooks in
other agents, and the plugin packages that Servo is to load (`F183`) expect them.

The loop also ends a turn at every reply without a tool call, and nothing could change that but a message from the owner.

## Decision

- **A handler of `session_start`, `user_message`, or `tool_after` may return `context`**, a text for the model. The model reads it
  in the `user` role on the wire, inside a frame that names the hook and says that it is not the owner's, as it reads an agent's
  answer. It is a record of its own in the log, `hook.context`.
- **A new event, `pre_turn_end`, may refuse the end of a turn.** It fires when the model has finished its answer and nothing waits
  to be read. Its reason reaches the model as a `context` does, and the turn goes on.
- **At most five times in a turn.** Then the turn ends with a warning. It is not a setting.
- **Only in the main session**, and never after an interrupt, an error, or a stop. A handler that fails lets the turn end.
- **The names are Servo's own.** A package's hooks are translated from its format when they are loaded.

The loop stays fixed: a refusal does what a message from the owner sent into the turn does already.

[Configured user handlers](../tech/plugin-system.md#configured-user-handlers-f51-adr-0040) has the contract.

## Alternatives Considered

### The text as a developer message
- **Pros**: the model follows it more strictly.
- **Why rejected**: a hook that runs a linter repeats text from files, which an attacker may have written. It must not speak with
  the harness's authority.

### Append the text to the tool's output
- **Pros**: no new record.
- **Why rejected**: the log would say that the command printed it, and it fits only one of the three events.

### Let `turn_end` refuse
- **Pros**: no new event.
- **Why rejected**: it fires after the turn is recorded as finished, and also for a turn that was interrupted or failed.

### No limit, and the handler counts for itself
- **Pros**: simpler, and a handler gets the count.
- **Why rejected**: a check that can never pass would spend the owner's money until someone looks.

## Consequences

- **Easier**: a project can state facts at the start, react to what a command printed, and hold the model to its checks.
- **Harder**: a hook can now cost model requests, and a careless one makes each turn five requests longer.
- **Harder**: whether a reply is the last one is known only after the handlers answered. A message that arrives while they run is
  read in the same turn.
- **Limit**: the model may ignore the text, because it is not an instruction from the owner or from Servo.

## Related

[Plugin system](../tech/plugin-system.md#hooks) · [Agent loop](../tech/agent-loop.md) · [ADR-0044](0044-hook-fault-policy-and-staged-events.md)
