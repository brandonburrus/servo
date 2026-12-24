---
type: Architecture Decision Record
title: "ADR-0074: A person's command carries no agent marker, and the session learns by name a secret the CLI prints"
description: Commands a person runs with `!` are refused nothing; `servo secret get` inside one names the secret to the session before printing, so the session redacts the value from everything it records, shows, and sends the model.
tags: [spec, adr, protocol, secrets]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0074: A person's command carries no agent marker, and the session learns by name a secret the CLI prints

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amends**: [ADR-0030](0030-person-run-shell-commands.md)
**Amended by**: [ADR-0054](0054-command-permissions.md) · [ADR-0078](0078-a-command-reads-only-its-own-processes.md)

## Context

[ADR-0030](0030-person-run-shell-commands.md) kept `SERVO_BASH=1` on a command a
person ran, because its output reaches the model. In use that refused the person
their own tools: `!servo secret get` could not pipe a key into anything, and the
refusal protected nothing the person did not already have.

What needs protecting is the output, not the act. The session already redacts it,
but exact-value matching knows only values the session process has resolved, and
`servo secret get` is another process. A secret no pattern recognizes would reach
the log and the model as written.

## Decision

**A person's command runs without the marker.** Its environment has no
`SERVO_BASH`, and so neither do the processes it starts. Its `SERVO_TOKEN` is
minted for that command, as each `bash` call's and job's is
([ADR-0054](0054-command-permissions.md)), which is how the session tells the
person's command from anything the model left running. The dispatcher marks every
invocation except one that presents the running command's token, comes from a
process that command started, and does not ask to be marked. A job a person's command starts keeps the marker: its log is for
`job logs`, which the model reads.

**Printing a secret names it first.** Inside a session (`SERVO_SOCKET` and
`SERVO_TOKEN`), `servo secret get` sends `secret.resolved {name}` over the
dispatcher socket. The session reads that secret from its own store, which makes
its value one the redactor knows, and only then does the command print. The
message carries the name and never the value. The session keeps what it read for
as long as it runs, whatever the store remembers. When the session does not learn
the secret, the command prints nothing and exits 2, and so it does when the
session cannot be reached: a live socket can be unlinked, and macOS refuses a
connection to one whose queue is full. The command reads the secret again after
the session has, and prints nothing if it changed in between.

**Only a running `!` command names a secret.** A learned value is one that output
is checked against, so a model that could make the session learn any secret could
test guesses at it: a right guess comes back redacted. The session refuses
`secret.resolved` without the running command's token.

**A line that reads a secret is asked about before it runs.** A sandbox keeps the
command from the store, and in a pipeline the refused read is not the line's
status, so the next program would be handed nothing without a question. Under a
sandbox, a `!` line whose words name `<program> secret get` raises
`approval.requested` with no refusal and no exit code. The person runs it without
the sandbox or not at all.

**Redaction reads its values at each use.** A pass no longer copies the values
when a command starts, and an open stream takes a further stage when new ones
appear. The screen, the log, and the model therefore get one copy, with the
marker.

`servo session rename --current` uses the same socket (`session.rename`), because
a session holds its own lock and cannot be renamed from outside while it runs.

## Alternatives Considered

- **Keep the marker on `!`.** Rejected by the owner: a person may want to pipe a
  secret.
- **Send the value over the socket.** Rejected: the session can read it itself, so
  nothing secret needs to travel or be accepted from a caller.
- **Redact inside `servo secret get`.** Rejected: piping the real value into a
  program is the point. What must be redacted is what the session captures.
- **Rely on patterns.** Rejected: they recognize known formats only.
- **Document a form that takes the value first** (`v=$(servo secret get x) && …`)
  instead of asking ahead. Rejected by the owner: a plain pipe would still hand a
  program nothing.
- **Let any command of the session name a secret.** Rejected: it is the
  guessing oracle above.
- **A field on `ShellCall`.** Rejected: it breaks core's API. The session derives a
  shell without the marker instead.

## Consequences

- A person cannot read a secret on the screen with `!`; it shows the marker. They
  can pipe it, or run `servo secret get` in their own terminal.
- Where commands are sandboxed, a line allowed to read a secret runs wholly
  without the sandbox, and every script it runs with it.
- The line is read as words. A read made from a script, a variable, or an alias is
  not asked about ahead: it meets the sandbox as any refusal does, and a pipeline
  there can still hand on nothing. Text that only mentions the command is asked
  about too.
- A secret read from a hook or a script outside a `!` command, inside a session,
  is refused.
- A transformed value (base64, hex, split, reversed) is not matched, and neither is
  a value shorter than 8 characters unless a pattern recognizes it.
- Learned values live as long as the session process. A value a command wrote to a
  file is not recognized after a resume.
- A process that outlives its session still carries `SERVO_SOCKET`, so
  `servo secret get` in it prints nothing until the variable is unset.
- The token is in the environment of the person's running processes. A
  sandboxed command cannot read it there ([ADR-0078](0078-a-command-reads-only-its-own-processes.md)). One
  with no sandbox can, but the token counts only from a process the person's
  command started. `SERVO_BASH` stays a guardrail and not containment.
- A process that drops `SERVO_SOCKET` prints without telling anyone.
- A long output is shown as its two ends; a value that straddles a cut can show in
  part, as any known value can today.

## Related

[Tech spec: Executors](../tech/executors.md#person-run-commands) ·
[Tech spec: Protocols](../tech/protocols.md#dispatcher-protocol)
