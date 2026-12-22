---
type: Architecture Decision Record
title: "ADR-0053: Background job logs are redacted as they are written"
description: A job's log holds only what the session's redaction released, the same rule spilled command output follows, instead of the raw bytes redacted on each read.
tags: [spec, adr, sessions, jobs, security]
status: stable
generated: { by: "claude-code/claude-sonnet-5-6", at: "2026-12-22T00:00:00Z" }
---

# ADR-0053: Background job logs are redacted as they are written

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0036](0036-session-owned-background-jobs.md)

## Context

[ADR-0036](0036-session-owned-background-jobs.md) keeps job logs raw on disk and
redacts them whenever the model or the owner reads them. Spilled command output
is redacted before it reaches its named file, so a job log was the one command
output a secret stayed in for the life of the session, readable by anything that
opens the file without going through `job logs`.

## Decision

The core background service redacts a job's output as it arrives, through the
session's redaction boundary, and writes only what that pass released to
`<session>/jobs/<id>.log`. No unredacted byte is ever in the named file. The pass
is the one spilled command output takes: the contributed redactor plus the values
known when the job starts, held back while a match could still be incomplete,
and withheld past 16 KiB for a redactor that cannot stream.

With no redactor the log holds the command's own bytes, as before. Reading a log
still redacts what is displayed, which covers a value the session learned after
the job started.

## Consequences

- A running job's log can trail its output: text a match could still continue is
  written once it is settled, and a redactor that cannot stream writes nothing
  until the job ends.
- With a redactor installed, bytes that are not UTF-8 are stored as replacement
  characters. Spilled output keeps them by holding the raw bytes in an unnamed
  file until the command ends; a log read while its job runs cannot be swapped
  that way.
- The log cap (`jobs.max_log_bytes`) applies to the redacted text.
- A value first resolved after a job started is not removed from that job's file,
  only from what is displayed.

## Related

[Tech spec: Plugin system](../tech/plugin-system.md) · [ADR-0036](0036-session-owned-background-jobs.md)
