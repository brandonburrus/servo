---
name: roadmap-drift-cleanup
description: Walk open roadmap milestones, tick confirmed exit gates, close milestones, fix drift, and log changes
inputs:
  start (text, default M9): First milestone to walk
limits: { requests: 258 }
---

# Branch
- run: git checkout -b spec/roadmap-drift-cleanup main && git status -sb

# Plan
- read only
- outputs: milestones (list)

Read spec/roadmap/milestones.md. List every milestone from {{start}} onward that is not closed, in order.

# Walk
- for each: milestone in Plan.milestones
- at once: 1
- stop when: any of Confirm.answer = stop

## Report
- read only
- outputs: features (list), gates (list), drift (list)

For {{milestone}}, read spec/roadmap/milestones.md, spec/roadmap/open/, spec/roadmap/delivered/, and spec/tech/. List its open features, its exit gates, and every stale drift line in spec/tech/ that still describes this milestone's work as planned, not yet built, or left.

## Confirm
- ask: all, some, none, stop

For {{milestone}}, the open features are {{Report.features}}. The exit gates are {{Report.gates}}. Which exit gates has the owner confirmed done? Choose all when every gate is done, some when only some are confirmed (name them in the comment), none when none are done yet, or stop to stop walking milestones.

## Update
- if: Confirm.answer = all or Confirm.answer = some

In {{milestone}}, tick the exit gates the owner confirmed done ({{Confirm.answer}}; {{Confirm.comment}}). If every exit gate is now checked, close the milestone in spec/roadmap/milestones.md and move its finished features to spec/roadmap/delivered/. Fix the stale drift lines in spec/tech/: {{Report.drift}}. Write a dated entry in spec/log/ describing what changed. Run task spec:check and task spec:roadmap, and fix anything they report.
