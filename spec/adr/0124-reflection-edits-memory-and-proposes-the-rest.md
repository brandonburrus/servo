---
type: Architecture Decision Record
title: "ADR-0124: Reflection edits memory by itself, and proposes every other change"
description: A reflection plugin learns from finished sessions; it changes the owner's memory without asking, and a change to the project only after the owner has read and accepted it, which keeps the project trusted.
tags: [spec, adr, plugins, memory, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0124: Reflection edits memory by itself, and proposes every other change

**Status**: Proposed
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md), [ADR-0109](0109-an-edit-in-an-app-keeps-trust.md)
**Amended by**: [ADR-0159](0159-reflection-runs-by-itself-and-is-set-up-on-a-page.md), [ADR-0180](0180-an-accepted-suggestion-goes-to-a-branch-of-its-own.md)

## Context

A mistake that the owner corrects comes back in the next session, unless somebody writes a rule. Few do, and the files that hold rules go stale. A model can read what
happened and suggest the change. It reads what an attacker may have written, though, and what it changes steers every later session.

## Decision

1. **Memory is changed without asking** when the owner's words or the commands carry the lesson. It is the owner's own, is not part of the code base, has no authority, and each edit can be undone. A lesson from commands that may weaken security waits for the owner, also when that is not clear. `memory.approve` can
   make reflection's edits wait, apart from the model's.
2. **Everything else waits for the owner**, who sees the exact change and the words that led to it: context files, skills, agent definitions, workflows, hooks, and permissions.
3. **An ordered list decides which kind of change a lesson becomes**, and what is there is changed before something is added. No change makes a permission, a hook, the sandbox, or trust looser.
   A command is blocked only when the owner forbids it. A preference is a line.
4. **Reflection looks after the context files too**, and not only after what sessions teach: stale, doubled, and contradicted lines.
   Code first finds which kinds a project uses, such as `AGENTS.md`, `CLAUDE.md`, Copilot instructions, and Cursor rules, since there can be several. A new line goes into each
   that holds at least half as much text as the largest, so a leftover file of another tool gets none.
5. **Evidence is what the owner typed by hand or dictated to Servo, what ran and how it ended, or a line that is wrong**, and code checks that it is there. What commands returned is not read.
   What may become a memory unasked is settled before any file of the project is read. What rests on the model's words waits for the owner, and so does whatever no rule names.
6. **One correction is enough**, by the owner or by the model itself. A habit, such as a job with the same steps, takes two times. A suggestion that the owner declines is remembered, and the same lesson is not suggested for the same place again.
7. **The lesson is written by a call that sees only that evidence**, which includes text of the model for a few kinds, none of which becomes a memory unasked. No reflecting call has tools.
8. **An accepted change keeps the project trusted**, if it is all that changed since. [ADR-0109](0109-an-edit-in-an-app-keeps-trust.md) allows this for an edit
   that the owner types in an app. Here a model wrote it, so the page has to show all of it before it can be accepted. It matters for skills and `.servo.json`, since trust does not cover context files.
9. **What is wrong outside the project can be corrected there**, such as a ticket. An accepted suggestion starts a session that can run the command of that one MCP server and nothing else, and Servo asks again
   with the exact change, in every permission mode, because others see it under the owner's name.
10. **It says which memories a session needed**, and code orders the list from that. An order changes no text, so nobody is asked.
11. **The owner chooses what it may change**, with `reflection.changes`. A lesson whose kind is off goes to another place that can carry it, or is dropped.
12. **It runs by itself only when the owner turns that on.** It sends past sessions to a model and costs money.
13. **A suggestion can be talked over in a review**, a session that the owner starts. Only that session has a command for the model, which can revise a suggestion, and neither decide on it nor turn it into a memory.

[Reflection](../tech/reflection.md) is the full contract.

## Alternatives Considered

- **Wait until something came up twice.** Fewer wrong suggestions. The owner would have corrected the same thing several times before anything happened, and be annoyed by then.
- **Ask about memory too.** One rule for everything. The owner chose against it: memory is theirs, and questions about small facts would hide the ones that matter.
- **Let every lesson from commands wait.** One plain rule, and no list of what is dangerous. The owner chose against it: most of them are harmless, and only what may undermine security is worth a question.
- **Change the project without asking**, on a branch or uncommitted. Less to do for the owner. A line in `AGENTS.md` reaches everybody who works there, and one that came
  from an attacker would too.
- **Let the model that worked reflect at the end of its session.** No second reading. It spends the most expensive model on the longest context, and a session that is closed
  or crashes teaches nothing.
- **Run each suggestion against the failed task first**, as Harness² does. The best evidence there is. Each suggestion would cost several whole sessions, so it waits until
  suggestions have proved worth reading.
- **Read command output too.** Little is lost without it, and most of a session's text is output.

## Consequences

- The owner decides about their project, and one key does it.
- Servo does not act for anybody here, as [ADR-0146](0146-the-model-or-the-user-acts.md) asks. The owner starts reflection or turns it on, a model finds the lesson, and Servo checks it and keeps what the rules allow.
- More suggestions are wrong than if they waited, and each wrong one costs one key once.
- A lesson that shows only in a command's output is missed.
- A false memory can come from true words. It is cheap to undo, and it can go unseen for a while.
- A plugin can read the owner's other sessions, in a shortened form, and has to say so.
- Three or four requests are made where one would do, so that text from a page cannot word a lesson.
- What weakens security in a way that neither code nor the model recognizes is saved unasked.
- The log records which parts of a message came from keystrokes or Servo's voice input, and older sessions teach nothing by the owner's words.
- Hooks are suggested only once a handler can run in the sandbox.

## Related

[Reflection](../tech/reflection.md) · [Memory](../tech/memory.md) · [ADR-0123](0123-memory-is-the-owners-and-the-model-keeps-it.md)
