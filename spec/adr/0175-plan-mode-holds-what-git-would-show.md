---
type: Architecture Decision Record
title: "ADR-0175: Plan mode holds what git would show"
description: "Until the owner answers a plan, the sandbox keeps the model from every change that git would show. Folders that git ignores stay writable, and the tasks of an approved plan are kept by Servo."
tags: [spec, adr, sandbox, plugins, sessions]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# ADR-0175: Plan mode holds what git would show

**Status**: Accepted
**Date**: 2026-12-31
**Deciders**: @brandonburrus

## Context

Plan mode was parked because nothing said what it holds, and task lists because models stop keeping them. A mode that only asks the model not to write is an instruction like any other. One that makes everything read-only breaks builds and
tests, which a good plan needs. The owner said on 2026-12-31 that the model shouldn't make a change that git would show, and that tasks belong to a plan.

## Decision

1. **The line is what git would show.** Tracked files, new files that git would list, and `.git` are read-only. A folder that an ignore pattern covers is writable, but can't be replaced. A single ignored file isn't.
2. **The sandbox holds it**, by switching the model's commands to an executor like the one of read-only sessions. Without a sandbox it is an instruction, and Servo says so.
3. **In a folder without git, all of it is read-only** where the sandbox runs.
4. **The model or the owner starts it, and only the owner approves.** The model can start it by itself, unless a setting says otherwise, and has to ask the owner to leave it, except when it started plan mode itself and proposed nothing yet.
5. **The approval lets the project be changed, and nothing else.** The plan's words are the model's, so no permission follows from them.
6. **The approved plan is a copy that doesn't change.** Its tasks are kept by Servo, and the model marks them. The model may change tasks while the approach stays the same. When the approach changes, it proposes the plan again, and the project is held until the owner answers. The approved plan is pinned in the context until it ends, and the model can't withdraw that.
7. **Servo reminds, and never blocks or marks.** A turn that ends with open tasks gets one more request.
8. **Each plan has a numbered folder in the session**, `$SESSION/plan/<id>`, and each session has a scratch folder for anything else. Both are kept with it.

## Alternatives Considered

- **Everything read-only, with build output sent elsewhere.** One rule, and no list of folders. The first build in each plan would start from nothing, and tools without such a setting would fail.
- **Every ignored path writable.** Closest to "what git would show". `.env` and a local database are ignored too, and git can't bring them back.
- **A list of known build folders.** It would miss some of each language and has to be kept up. Git's list is the project's own.
- **Asking for each write.** Many questions, where one answer to the plan is the point.
- **A new permission mode.** Permissions decide on commands by their words, and any program can write. It would also take the place of `auto` or `manual`, which still have to hold for everything outside the project.
- **The task list in the plan's file.** The model could edit it with any command, and the file and the list that Servo reminds of would drift apart.
- **Holding a turn open until every task is done.** That is a [goal](../tech/goals.md), with limits of its own.

## Consequences

- An ignored folder with data in it isn't protected, as in every session.
- A session needs two executors, and whatever read "read-only" once at its start has to read it for each call.
- What isn't a file of the project, such as a push or a deploy, is held by the permissions alone.
- A turn that ends with open tasks costs one more request.

## Related

- [Plans](../tech/plans.md), [Executors](../tech/executors.md), [ADR-0146](0146-the-model-or-the-user-acts.md), [ADR-0035](0035-owner-questions.md), `F116`
