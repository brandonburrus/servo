# ADR-0009: Record a reaped command in the log, and say so in the interrupted result

**Status**: Proposed
**Date**: 2026-12-09
**Deciders**: @brandonburrus

## Context

[ADR-0008](0008-reconcile-an-orphaned-command.md) reconciles a command that outlives a `kill -9`, and deliberately kept the outcome out of the log: one line on stderr, "the model never needs this fact, and a committed event would mean a schema change for something no reader folds".

Both halves of that have since failed in practice. The line goes to stderr, so `--events-jsonl`, `session inspect`, and any frontend that is not the CLI cannot see it at all: the log says a turn was interrupted and nothing about a process that was still writing to the workspace when the resume began. And the model does need the fact. The repair writes `tool.finished{interrupted:true}` for the call the dead process was running, with an empty output, because the log cannot say what happened in that shell. A resumed model reading that result has every reason to run the command again — the file it already wrote, the migration it already applied, the branch it already deleted — and nothing in the transcript warns it off.

Two separate questions follow: where does the *record* live, and what does the *model* read.

## Decision

Two artifacts, because they answer different readers.

**The log gets an event**, committed by `Session::resume` immediately after `session.resumed` and before the first new `user.message`:

```json
{"seq":12,"ts":"…","type":"command.reaped","pid":4711,"outcome":"stopped"}
{"seq":13,"ts":"…","type":"command.reaped","pid":4711,"outcome":"unverified","reason":"the group started 3600s away from the record"}
```

- `outcome` is `stopped` or `unverified`, mirroring `Reaped` minus the case worth no event: `gone` means the group had already ended, which `tool.finished{interrupted}` already covers.
- `reason` is present only for `unverified`, and is the executor's own words.
- The fold collects the records in `SessionSnapshot.reaped`, so a frontend or `session inspect` reads them from the same fold as everything else.
- stderr is rendered from the event by the frontend sink, not from the session's own return value. One source, so the line and the log cannot disagree. `--events jsonl` keeps the line as well: the workspace changed under the reader, which is worth one sentence even when the log is being piped.

**The interrupted result gets the fact**, in the one call it can belong to: the last `tool.started` the log records without a `tool.finished` after it, which is the only command the loop could have been running. Its synthesized `tool.finished{interrupted:true}` carries a sentence instead of empty output:

- still running and stopped: "…It was still running at the resume and was stopped, so whatever it did up to that point happened."
- a group it could not prove was its own: "…and was left alone, so what it did is unknown."
- the group already gone: "…Its process was gone at the resume, so it may have finished."

A call that never started keeps an empty result: nothing ran, so nothing is claimed.

## Alternatives Considered

### Say nothing (the ADR-0008 position)
- **Pros**: no schema change; the person is already told.
- **Cons**: the resumed model is the one that acts on the information, and it is the one reader that never gets it. The person is told once, in a scrollback they closed.
- **Why rejected**: the failure it causes is a duplicate command against a workspace the first command already changed.

### Put the note in the result only, no event
- **Pros**: smallest change; fixes the model's blind spot.
- **Cons**: the record is still only stderr, so the log cannot answer "was anything reaped before this turn" — the question `session inspect` and a bug report both start with.
- **Why rejected**: the transcript is the session; a fact about the workspace belongs in it.

### A synthetic user or system message at resume
- **Pros**: impossible for a provider encoder to normalize away.
- **Cons**: writes a turn into a conversation nobody said, which every later fold, budget estimate, and context-edit policy then has to special-case.
- **Why rejected**: the note belongs to the call it describes, and `tool.finished` for that call is exactly where.

### Extend `session.resumed` with a `reaped` array
- **Pros**: no new event type.
- **Cons**: `session.resumed` is a summary of the log's continuity (a count, a byte count, a version); a list inside it grows without bound as more is discovered, and every reader that only wants `recovered_events` pays for the list.
- **Why rejected**: one event per fact folds naturally; a nested list does not.

## Consequences

- **Easier**: the record survives the process, so `session inspect`, `--events-jsonl`, and any frontend see a reaped command without asking the CLI. The resumed model knows whether its last command may have done something, which is what stops the duplicate.
- **Harder**: the protocol gains a variant, which every exhaustive matcher and every encoder must notice. The repair is no longer purely a function of the log — `recovery_with` takes the leftover as an argument — so its callers must pass what the executor found, and a caller that passes nothing gets the old empty result.
- **Deliberately not a `warning`**: `warning` means the harness caught itself doing something imperfect. A reaped command is a fact about the workspace, and the two are read by different code.
- **stderr is now downstream of the log**, so a frontend that suppresses events silences the line too. That is the intended reading of "one source".

## Revisit When

- A frontend needs a record of a command reaped outside a resume (a shutdown path, a background job).
- More than one call can be in flight when a resume happens, which would make "the last started call" no longer unique.

## Related

[Tech spec: Resume and recovery](../tech-spec.md#resume-and-recovery) · [Event schema](../tech/protocols.md#event-schema) · [ADR-0008](0008-reconcile-an-orphaned-command.md)
