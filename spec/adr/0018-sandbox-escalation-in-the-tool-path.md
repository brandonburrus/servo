---
type: Architecture Decision Record
title: "ADR-0018: The executor detects denials, and the core tool path asks and reruns"
description: Sandbox escalation is a capability of the executor driven by the loop, not a tool_after hook; denials are read from the macOS kernel log and an approval grants one rerun.
tags: [spec, adr, sandbox]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-17T00:00:00Z" }
---

# ADR-0018: The executor detects denials, and the core tool path asks and reruns

**Status**: Proposed
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0007](0007-sandbox-as-pluggable-executor.md), [ADR-0015](0015-macos-containment-policy-and-egress.md)
**Amended by**: [ADR-0054](0054-command-permissions.md)

## Context

The plan for `F36` was a `tool_after` hook that noticed a sandbox denial, asked
the owner, and reran the command. The hook surface cannot do that: a hook gets no
shell, executor, or session handle; it is timed out after five seconds, which
turns off the whole plugin; and a cancelled turn skips it.

[ADR-0007](0007-sandbox-as-pluggable-executor.md) also expected denials to be
recognized from command output. With network off, `curl` reports only that a
name did not resolve, so output says nothing reliable.

## Decision

**The executor owns detection and enforcement.** A child reports what it was
refused (`ExecChild::denials`), the executor says what narrow grant would get
past those refusals (`Executor::grant_for`), and a spawn carries the grant once
approved (`SpawnSpec::grant`). An executor that cannot honor a grant stays
confined.

**The core tool path owns the question.** After a command that exited nonzero
with denials, the loop records `approval.requested`, gets an answer from the
person or the headless policy, records `approval.resolved`, and reruns the whole
command once if allowed. One call still has one result.

**The `macos` executor reads the kernel log.** Every deny rule of a spawn's
profile carries a random tag. A `log stream` filtered to the `Sandbox` sender is
started once per executor, and after a failed command a canary denial marks how
far the stream has to be read. Entries that are not exactly a header line and
the tag line are dropped, so a file name cannot forge one.

**Two grants are offered.** The narrow one adds the denied path's folder (the
path itself when the folder holds the home directory, a protected path, or a
writable root) or network access for
that run, and never lifts a protected path, a write-denied path, or a deny rule.
The other runs the command with no sandbox. The headless `always` policy grants
only the narrow one.

A granted run has its process group killed when it ends, so a background child
does not keep the grant.

## Alternatives Considered

- **A `tool_after` hook with the hook surface widened** to rerun, ask, and
  outlive its timeout. Rejected: it hands a plugin the loop's job.
- **Match `Operation not permitted` in the output.** Rejected: misses every
  network denial with network off and matches ordinary permission errors.
- **`log show` after each failed command.** Rejected: about 0.8s on every
  failure, including a `grep` with no match.
- **Always rerun unsandboxed.** Rejected as the only choice: one answer would
  expose credentials to the command.

## Consequences

- The loop changed for a feature, against the goal that extensions need no loop
  change. The additions to the plugin interface are the executor methods above.
- A rerun repeats the command's earlier side effects.
- A process that leaves its group with `setsid` outlives the kill and keeps its
  grant.
- Under `always`, anything not protected can be written by a command steered
  into asking.
- A log with approval events cannot be opened by an older build.
- Reading the unified log was verified for an administrator account only. When
  it cannot be read, the session says so once and no kernel refusal is seen, so
  only an egress broker refusal can still start an escalation.

## Related

[Tech spec: Executors and sandboxing](../tech/executors.md#executors-and-sandboxing)
