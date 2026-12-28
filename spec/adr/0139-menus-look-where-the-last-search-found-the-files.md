---
type: Architecture Decision Record
title: "ADR-0139: Menus look for a project's trust files where the last search found them"
description: What the terminal lists and changes in the config beside a session reads the project's files again but searches its folders only when one is gone or new where a start opens files.
tags: [spec, adr, config, security, performance]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0139: Menus look for a project's trust files where the last search found them

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0097](0097-draw-before-trust.md)

## Context

Everything that reads the config also asks whether the project is trusted, and each time searched every folder of it for the
files that trust covers. Turning a plugin off on `/plugin` did that five times: three reads of the change itself, the reload of
the session, and the list the page then shows. In a project of 30,000 folders that was 0.7 of the 0.8 seconds the person waited,
and one search takes 1.3 seconds in the largest project known.

## Decision

1. **A process that holds a session keeps where its last search found the files**, in memory. It is given to what is listed or
   changed in the config beside a session: the plugins, the names of models, whether a provider is set up, the check of an
   edited setting, and turning a plugin on or off.
2. **It says where files are and decides nothing**, as in [ADR-0134](0134-a-start-checks-the-files-it-knows-first.md). Each use
   reads every file again and asks the trust store. One that is gone, or a new one where a start opens files, brings back the
   whole search, whose result is kept in its place.
3. **One command searches once.** The three reads of a plugin toggle are still three decisions, also in `servo plugin enable`
   and `disable`, and share one search.
4. **What a session runs on is searched in full, as before**: a reload, a session opened later, an agent, a new worktree, and
   the answer to a trust question.

## Alternatives Considered

- **Keep the decision itself.** A config that changed since would count as trusted.
- **Share it with the reload too.** A reload is where a person expects new files to be found.
- **Only show that it works.** The page says so as well, but a second is long for a switch.

## Consequences

- **Easier**: a menu takes the same time in a large project as in a small one, apart from one search for a reload.
- **Risk**: a new trust file where a start opens nothing, such as a skill in a folder that is not hidden, does not make a list or
  a toggle refuse the project. Nothing of the file loads, and the next reload or start asks about it.

## Related

[Configuration](../tech/config.md)
