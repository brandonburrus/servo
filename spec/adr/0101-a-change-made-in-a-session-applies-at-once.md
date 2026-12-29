---
type: Architecture Decision Record
title: "ADR-0101: A config change made in a session applies at once"
description: /config and /plugin have the running session use what they change, at once or when its turn ends, instead of telling the person to run /reload.
tags: [spec, adr, config, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0101: A config change made in a session applies at once

**Status**: Accepted
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0023](0023-config-commands-and-overrides.md)
**Amended by**: [ADR-0142](0142-a-session-keeps-its-prompt-and-is-told-what-changed.md)

## Context

ADR-0023 has `/config` write the user file and never touch the running session, so that one
path, `/reload`, changes a session and nothing lands in the middle of a turn. A person who
turns a plugin off on a page, or picks a value there, then sees a change that has not
happened, and has to know a second command to finish it.

## Decision

**A change made in a session is applied by the command that made it.** `/config` and
`/plugin`, their pages and their typed forms alike, call `SessionDriver::apply_config` after
a write that `/reload` would pick up.

- It is the same reload, so one path still changes a session, with the same checks. An idle
  session has it before the command answers.
- **Nothing lands in the middle of a turn.** While one runs, the reload waits until it ends,
  and the answer says so. Permissions alone apply from the next command, because a person
  who tightens them means the turn they are watching.
- A setting that is read when a session or Servo starts still waits for that, and the answer
  says which.
- A session that cannot take a change keeps what it had. The file keeps the change, and the
  person is told both.

The rest of ADR-0023 stands. `servo config` and `servo plugin` in a shell write the file and
apply nothing, and `/reload` stays for files that were edited by hand.

## Alternatives Considered

### Keep the report and add an "apply" key to the pages

- **Why rejected:** nobody changes a setting in a session in order to not use it there, so the
  key would be a second step every time.

### Watch the config file and apply whatever changes

- **Why rejected:** a half-finished edit in an editor would reach a running session, and so
  would a project file that a pull changed.

## Consequences

- A change to a setting that the system prompt is made from starts a new cached prefix on the
  next request, as `/reload` does. Several changes during one turn are one reload.

## Related

[Configuration](../tech/config.md#editing-from-a-session) · [Plugin system](../tech/plugin-system.md#session-api) ·
[Surfaces](../tech/surfaces.md)
