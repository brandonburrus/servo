---
type: Architecture Decision Record
title: "ADR-0056: A subagent is a background job backed by a child session, and budgets cover the whole tree"
description: "The host's background service holds child sessions beside processes, so agents share job IDs, waking, stopping, and cleanup; agents always report back, and a session's limits cover everything it started."
tags: [spec, adr, agents, jobs, budgets]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0056: A subagent is a background job backed by a child session, and budgets cover the whole tree

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md) · [ADR-0036](0036-session-owned-background-jobs.md) · [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)
**Amended by**: [ADR-0111](0111-waiting-is-a-command-of-its-own.md) · [ADR-0167](0167-an-agent-can-be-another-program.md)

## Context

`F54` lets a session delegate work to other sessions. Most of it exists. A plugin can start
a child session, and the background service from
[ADR-0036](0036-session-owned-background-jobs.md) can run commands, wake the session, and
clean up. On 2026-12-22 a test command that starts a child was run twice at once in two
ways, through `job start` and with `&` in one shell line. Both worked with no change to
Servo.

That leaves three gaps. Running an agent as a process that waits on a child ties up a
process and a dispatcher connection for each one, and the dispatcher serves 64. A message
cannot reach a child that is running, because `spawn` returns only after its first turn. And
every session is budgeted alone, so a limit on the parent does not bound what it starts.
[ADR-0029](0029-publish-the-budgeting-plugin.md) names that gap.

## Decision

1. **The background service holds child sessions as well as processes.** An agent is a job.
   The service hands out the IDs, so both kinds share one numbering, waking, stopping, and
   session-end cleanup. `job` commands work on agents, with a flag to pick one kind. The
   `agents` and `jobs` plugins each work without the other.
2. **`agent` has its own commands for what only an agent has**: a conversation to read, a
   message to send, and a definition.
3. **An agent always reports back.** Its last message reaches the parent at its next model
   request or in a new turn. A command still reports only when the model arms `job wake`.
4. **A session's limits cover its tree.** The budgeting plugin checks a request against the
   session that sends it and every session above it.
5. **A scheduler in core covers each tree.** The background service belongs to one session,
   so slots, the queue, and shared spending need an owner above it. It limits how many agents
   run and queues the rest. An agent that is waiting on its own agents holds no slot.
6. **An answer arrives with less authority than the notice about it.** Servo's facts are a
   developer message. The agent's words are a separate message in the `user` role that is
   never treated as the owner's.
7. **The parent's log is the only record of its agents**, delivery included, so a crash can
   neither lose nor repeat a result.

[Subagents](../tech/subagents.md) is the full contract.

## Alternatives Considered

### `agent` waits, and `job start -- agent` is the background form
- **Pros**: works today; two small commands that compose.
- **Cons**: a process and a connection for each agent, at most 64; no way to message a
  running agent; the model has to combine two commands and then read a log.
- **Why rejected**: the owner wants agent commands with jobs integrated underneath.

### A separate manager in the agents plugin
- **Pros**: no change to the background service.
- **Cons**: a second set of IDs, wakes, and cleanup, and a crash path of its own.
- **Why rejected**: ADR-0036 put process lifetime in the host so that a disabled or
  reloaded plugin cannot leave work running. The same reason holds for a child session.

### Each session keeps its own budget, and the total is reported
- **Pros**: nothing changes in budgeting.
- **Why rejected**: a $5 limit with eight agents could spend $45, so the limit would not mean
  what it says.

### Refuse to start past the cap
- **Pros**: simpler than a queue.
- **Why rejected**: the model would have to plan around a number it should not need to know.

## Consequences

- **Easier**: workflows (`F58`) can start and wait on many agents with what this adds.
- **Harder**: the background service has two kinds of entry with different ends. A process
  exits; a session can be continued.
- **Changed**: a limit now stops sooner for a session whose children spend. The children the
  compaction summarizer starts count too.
- **The jobs plugin stops choosing IDs.** It asks the service, and its stored records keep
  their format.
- **The model can now cause host-side git commands**, so those run with repository hooks off,
  and those that run the repository's filters run in the sandbox.
- The log's schema version went up to 5 for the new event kinds.
- A new published crate, `servo-agent-plugin-agents`, joins the set at the next release.
- **Trust covers definitions.** The content digest of
  [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) takes in the Markdown files
  directly in `agents/` under the tool folders a definition is read from. A project that has some
  is asked to be trusted again once.
- **The `macos` executor has a read-only form.** It denies writes to the whole checkout after every
  grant, and for a linked worktree to the main checkout too, which
  [ADR-0015](0015-macos-containment-policy-and-egress.md) does not describe.

## Revisit When

- Agents have to outlive the process, which needs the background service that
  [ADR-0005](0005-process-per-session.md) excludes.
- A tree grows large enough that checking every session above on each request is slow.

## Related

[Tech spec: Subagents](../tech/subagents.md) · [ADR-0027](0027-settle-descendants-on-resume.md) · [ADR-0028](0028-worktree-plugin.md) · [ADR-0054](0054-command-permissions.md) · [Roadmap: F54](../ROADMAP.md)
