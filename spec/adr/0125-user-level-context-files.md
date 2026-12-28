---
type: Architecture Decision Record
title: "ADR-0125: User-level context files come from the Servo home"
description: Read AGENTS.md and CONTEXT.md from the Servo home as context files, AGENTS.md first and both before the repository's, whose files win where they differ.
tags: [spec, adr, context-files]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0125: User-level context files come from the Servo home

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus

## Context

The `context_files` plugin reads a repository's `AGENTS.md` and relatives from the
workspace root and its subdirectories, and nothing outside the workspace: a context
file is text the model is told to trust, and the workspace is the only place the
plugin may read one from. The owner wants instructions that apply to every session,
not just one repository, held in the Servo home beside user skills and agent
definitions.

## Decision

Read the Servo home (`SERVO_HOME`, otherwise `~/.servo`) for two user-level context
files, and load both when both are present: `AGENTS.md` first, then `CONTEXT.md`, then
the workspace root's files. The order is where they stand in the prompt. The prompt
says that they are the owner's for every project, and that the project's own files win
where they differ, because those are about the work at hand. `context_files.files` does not replace these two names. They are read under
the same per-file limits and deduplication as every other context file, load whether
or not a project is trusted, and are the only files the plugin reads outside the
workspace. No other tool's global file, such as `~/.claude/CLAUDE.md`, is read, and
the workspace's own files, nested files, and rule directories are unchanged.

## Alternatives Considered

### Read context files only from the workspace

- **Pros:** One boundary to explain, and the plugin never sees a file outside the workspace.
- **Cons:** The owner cannot set instructions for every session in one place.
- **Why rejected:** The owner asked for user-level instructions in the Servo home,
  and the home is the owner's own writing.

### Read every default context file name from the Servo home

- **Pros:** Matches the workspace default list.
- **Cons:** `CLAUDE.md`, `GEMINI.md`, and the Copilot file carry other tools' meanings,
  and the user-level set is small enough to name exactly.
- **Why rejected:** The owner chose `AGENTS.md` and `CONTEXT.md` only.

### Read other tools' user-level files, such as `~/.claude/CLAUDE.md`

- **Pros:** An existing setup would carry over without copying a file.
- **Cons:** Other tools' global layouts and trust meanings are not Servo's to load.
- **Why rejected:** The interoperability the owner wanted in this pass is limited to
  what they named.

## Consequences

- Every session's prompt gains the owner's `AGENTS.md` and `CONTEXT.md` when they
  exist.
- `context_files.disabled` still removes every context file, and the per-file caps
  apply to the user files too.
- The plugin now reads outside the workspace, only from the Servo home and only
  those two names.
