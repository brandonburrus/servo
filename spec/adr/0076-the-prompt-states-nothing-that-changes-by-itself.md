---
type: Architecture Decision Record
title: "ADR-0076: The system prompt states nothing that changes by itself"
description: The base prompt drops the date and the shell name, and PromptEnv drops its date field, so a resume on a later day keeps the provider's prompt cache.
tags: [spec, adr, core, sdk]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0076: The system prompt states nothing that changes by itself

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus

## Context

The base prompt listed the date and `shell: bash` in its environment block, and
`PromptEnv` carried the date to every prompt contribution. The model can run
`date`, and the one tool it has is already named `bash`, so both lines cost
tokens in every request to say what it could ask or already knew.

The date also worked against prompt caching. The prompt is rendered again on a
resume and on `/reload`, so a session picked up the next day sent a different
system message and paid for its whole prefix again, with nothing else changed.

## Decision

- The base prompt's environment block is `os`, `arch`, and `cwd`.
- `PromptEnv` has no `date` field, and `PromptEnv::new` takes three values. This
  is a breaking change to `servo-agent-sdk`.
- A prompt contribution states nothing that changes while the workspace,
  configuration, and plugins stay the same.

## Alternatives Considered

### Keep the date and fix it to the day the session started
- **Pros**: the prefix survives a resume, and the model keeps knowing a date.
- **Cons**: a session resumed weeks later tells the model the wrong day, and the
  stored date becomes one more thing a resume has to carry.
- **Why rejected**: a wrong date is worse than none, and `date` is always right.

### Drop the line and keep the `PromptEnv` field
- **Pros**: no breaking change.
- **Cons**: a contribution could still render the date and bring the problem back.
- **Why rejected**: the field exists only to be written into a prompt.

## Consequences

- **Easier**: a resume or `/reload` on a later day renders the same bytes, so the
  provider's cache still matches.
- **Harder**: a task that depends on today's date costs one command.
- **To revisit**: if models stop running `date` when the day matters.
