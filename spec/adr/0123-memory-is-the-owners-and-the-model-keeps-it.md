---
type: Architecture Decision Record
title: "ADR-0123: Memory belongs to the owner, and the model keeps it"
description: A memory plugin lets the model write short notes for later sessions without asking, outside the repository, in a message that has no authority; whose changes wait for approval is a setting.
tags: [spec, adr, plugins, memory]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0123: Memory belongs to the owner, and the model keeps it

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amended by**: [ADR-0158](0158-a-note-is-followed-and-permits-nothing.md)

## Context

Each session starts with what the repository says and nothing of what earlier sessions learned. `AGENTS.md` and skills cover what a team shares. They do not cover
what is true for one person or one machine, or what changes too often to commit. So the owner says the same things again.

Codex reads finished sessions with a model in the background, and drops what goes unused for 30 days. Claude Code has the model write notes while it
works, and keeps them until somebody removes them.

## Decision

1. **The model writes its own notes, while it works**, through one command that only its own line can use, and no script. Nobody is asked by default. `memory.approve` makes the model's changes wait for the owner, or reflection's, or both.
2. **Notes live in the Servo home, by repository**, and never in it. They are Markdown files that the owner can edit.
3. **A new session gets one line for each note, as a message** in the `report` role. A note has no more authority than an agent's answer.
   An untrusted project gets none, and runs that strangers can start get none and write none.
4. **Nothing is deleted because it went unused.** What does not fit in the list is still found by a search.
   Code fills the list with what earlier sessions needed, which [reflection](0124-reflection-edits-memory-and-proposes-the-rest.md) finds out. No model sorts it.
5. **Memory and [reflection](0124-reflection-edits-memory-and-proposes-the-rest.md) are two plugins.** Memory costs next to nothing and works alone.
   Reflection asks a model and costs money.

[Memory](../tech/memory.md) is the full contract.

## Alternatives Considered

- **Ask before each note.** Safer against false ones. Questions that come this often are answered without reading, or the owner turns memory off. It is a setting.
- **Only learn from finished sessions, as Codex does.** It does not depend on the model noticing. It costs a request for each session, and a note comes hours late.
- **Notes in the repository.** They would be reviewed and shared, and every session would leave changes to commit.
- **The list in the system prompt.** The model would follow it more strictly, which a note that may be false must not have. Each save would also void the
  prompt cache of the next resume ([ADR-0076](0076-the-prompt-states-nothing-that-changes-by-itself.md)).
- **Forget by time or use.** The list would stay short by itself. A fact that matters twice a year would be gone when it does.

## Consequences

- The model can save something false that it read. It is shown, names its session, and can be undone, but it is not prevented. The model cannot change the owner's own notes.
- A session's start costs up to about 2,000 tokens more.
- What the model does not notice is not saved, unless reflection finds it.
- Plugins get a protected folder that outlives a session, and can add text when one starts.

## Related

[Memory](../tech/memory.md) · [ADR-0102](0102-hooks-that-steer-the-model.md) · [ADR-0034](0034-checkpoints-plugin.md)
