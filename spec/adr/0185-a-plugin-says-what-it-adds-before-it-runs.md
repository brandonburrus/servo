---
type: Architecture Decision Record
title: "ADR-0185: A plugin says what it adds before it runs"
description: An installed plugin for Servo itself writes down what it adds and uses. The owner approves that before any of it runs, and Servo holds the program to it.
tags: [spec, adr, plugin, security]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0185: A plugin says what it adds before it runs

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0181](0181-a-plugin-from-outside-is-a-program-beside-its-session.md)

## Context

A plugin that is a program says what it adds when it calls `joinSession`. By then it runs with the owner's rights, so that is too late for the
question whether to install it.

## Decision

1. **A plugin for Servo itself is a part of an Agent Plugin**, with the same commands, sources, record, and updates.
2. **Its `package.json` says what it adds and uses** (`servo.adds`, `servo.uses`). The owner sees that, and nothing of it has run.
3. **Servo compares.** A program that adds more than was approved does not start, and what it did not say it uses is refused.
4. **The page says that this is no sandbox.** The program could do all of it in other ways, with the owner's rights.

## Alternatives Considered

- **Start it once in a sandbox to ask it.** What it says there need not be what it says later, and no sandbox runs on every system.
- **Show only its command line**, as for an MCP server. The owner would not hear that it can change commands or read the conversation.
- **Warn when it adds more, and go on.** The approval would then mean nothing.

## Consequences

- Whoever writes a plugin has to keep the file current. `servo plugin check` compares it, and writes it with `--write`.
- A plugin given by `--plugin` without `servo.adds` is held to nothing, so the first try needs no file.

## Related

[Agent Plugins](../tech/agent-plugins.md#a-plugin-for-servo-itself) · `F53` · `S1140`
