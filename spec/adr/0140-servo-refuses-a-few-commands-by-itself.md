---
type: Architecture Decision Record
title: "ADR-0140: Servo refuses a few commands by itself, in every mode"
description: A short built-in list of commands nobody recovers from is refused before entries and the mode, and the owner takes one back by spelling it out.
tags: [spec, adr, permissions, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0140: Servo refuses a few commands by itself, in every mode

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0054](0054-command-permissions.md)

## Context

The mode `all` runs whatever no entry names, so `rm -rf /` and `sudo` ran like anything else. Without a sandbox, nothing stood behind that. A reviewing model can
miss one, and costs a request. The owner asked for a built-in list in front of it.

## Decision

1. **A built-in list is refused in every mode**, before answers, entries that allow, and the reviewer. The [spec](../tech/permissions.md#commands-servo-always-refuses) has it.
2. **What a command is aimed at decides**, so that everyday work never meets it. `sudo` and its like are the exception, by owner decision.
3. **It refuses and never asks.** A question would come at the worst moment for nearly always the same answer, and `servo run` has nobody to ask.
4. **The owner takes one back with an entry that names the harm.** There is no setting of its own, and a project cannot do it.
5. **Every line is read for it**, in `all` without entries too. A line that cannot be read still runs there.

## Alternatives Considered

- **Ask about `sudo`.** One more security question, and a password that the command has no terminal for. The owner can choose it with `"sudo": "ask"`.
- **Leave `sudo` to the reviewer.** Then `all` has nothing, and a model decides about administrator rights.
- **Default `deny` entries in the config.** A `deny` always wins, so the owner could not take one back, and a glob cannot tell `rm -rf /` from `rm -rf /tmp/x`.
- **One setting that turns the list off.** Whoever needs `sudo` would lose the rest as well.
- **More on the list**, such as `curl ... | bash` or a forced push. People mean those. The reviewer weighs them.

## Consequences

- A session without entries now pays for reading each line, which the [targets](../tech/permissions.md#performance-targets) hold to a millisecond.
- It is no boundary. A script, `python -c`, or a path from a variable gets past it.
- The list will miss things. Adding one needs a test that everyday lines still run.
