---
type: Architecture Decision Record
title: "ADR-0134: A start checks the files it knows first, and searches the project once it is ready"
description: Where a search found a project's trust files is kept, so the next start of the terminal checks those and what it opens, and searches the rest in the background.
tags: [spec, adr, config, security, performance]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0134: A start checks the files it knows first, and searches the project once it is ready

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md), [ADR-0097](0097-draw-before-trust.md)
**Amended by**: [ADR-0151](0151-sessions-of-apps-check-the-files-they-know-first.md),
[ADR-0153](0153-a-host-goes-by-the-terminals-look.md)

## Context

To find the files that trust covers, a start reads every folder of the project, because a `SKILL.md` that git ignores
still loads. Reading the files is quick. Finding them took 1.3 seconds in a project of 93,000 folders on an M1 Pro, and
[ADR-0097](0097-draw-before-trust.md) keeps nothing of it for the next start.

The process of the first session already avoids that search. The terminal tells it where the files are, and it reads
those and looks for new ones only where a start opens files.

## Decision

A trusted project's list of files is kept from one start to the next, in `trust-files.json` beside the trust store.

1. **The list says where files are, and decides nothing.** A start reads every file on it, which has to be a regular
   file, and asks the trust store. `.servo.json` files, agent definitions, and the files of a `SKILL.md` in the root
   count by their bytes, and skills [by their names](0131-skills-are-trusted-by-name.md). It also looks for new
   files where a start opens them: config from the root down to the current folder, and skills and agents in hidden
   folders of the root, also through a link that leads upwards. The default skill and agent folders are looked up by
   name as well, because a file system can ignore characters of a listed one.
2. **It can only say yes.** The project has to be trusted by its own grant, or as a worktree through its main checkout.
   With any other answer, a listed file that is gone, or an unlisted one where the start opens files, the whole project
   is searched before anything of it loads.
3. **Using a list claims it first.** Under a lock and in one step, a start checks that the list has no mark and writes a
   mark of its own to disk. With a mark there, or none written, it searches in full. A worktree claims its own list and
   its main checkout's together.
4. **The whole project is searched once the session is ready.** If the start's mark is still there and the project is
   still trusted, the search writes what it found and takes the mark off. With any other result it deletes the list, so
   the next start searches in full and asks. A start whose search in front does not find the project trusted deletes the
   list too, whoever's mark it has.
5. **Only such a search makes a list.** A full search in front of the session writes nothing. When it took 50 ms or more
   and found the project trusted, one more follows in the background. That one first writes its mark, in place of any
   other and also when there is no list, and only then reads a folder.
6. **Config is read first.** When the user's config, the project's config for the current folder, or `-c` sets a
   `project_dirs`, the start searches in full. The process of the session checks this again.
7. **Only the first session of a terminal** uses a list, and the process that runs it, which the terminal gives it to. The
   answer to a trust question, `servo trust`, `servo run`, a reload, an agent, a new worktree, and a session opened later
   all search in full.

A list from another version of Servo counts as none, because that may look for other files. The sandbox denies commands
the file as it does `trust.json`.

## Alternatives Considered

- **Skip build output and what git ignores.** Skills there still load ([ADR-0065](0065-trust-walk-skips-linked-worktrees.md)).
- **Compare the times of folders.** Each folder would still have to be looked up, which is most of the work.
- **Watch the project.** That needs a process that always runs, and misses what changes while it does not.
- **Only make the search faster.** It would still grow with the project.
- **Have the search in front make the list.** It would have to write its mark before it knows how large the project is,
  so every start in a small one would pay for two writes to disk.

## Consequences

- **Easier**: the time until a trusted project is ready hardly grows with its number of folders.
- **Risk**: a new trust file where the start opens nothing, such as a `.servo.json` in another folder, is asked about by
  the next start and not by this one. Nothing of it loads before that.
- **Risk**: a list that lacks entries, because someone edited it, can go unnoticed until the background search when they
  are skills or when a worktree inherits its trust. None of them loads: what the start opens has to be on the list.
- **Harder**: the disk is busy for about a second after a start in a very large project. Leaving before the search ends
  has the next start search in full.
- A kind that is trusted by name in future, such as workflows, has to be found where a start opens it.

## Related

[Configuration](../tech/config.md) · [ADR-0072](0072-linked-worktrees-inherit-trust.md)
