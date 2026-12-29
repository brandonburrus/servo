---
type: Architecture Decision Record
title: "ADR-0151: Sessions of apps check the files they know first"
description: Each session that an app opens may use the kept list of a project's trust files, as the first session of a terminal does.
tags: [spec, adr, config, security, performance]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0151: Sessions of apps check the files they know first

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0134](0134-a-start-checks-the-files-it-knows-first.md)
**Amended by**: [ADR-0153](0153-a-host-goes-by-the-terminals-look.md)

## Context

The first session of a terminal checks the files that an earlier search found, and searches the whole project once it is
ready ([ADR-0134](0134-a-start-checks-the-files-it-knows-first.md)). Every other session searches first.

An app has no first session. It runs `servo rpc` for as long as it is open, and its owner starts sessions in it all day.
Opening one in a project of 998,000 files took 2.8 seconds on an M1 Pro, nearly all of it that search, made once by
`servo rpc` and once more by the session's host. The owner's config also named the folders of skills and agents, all of
them default ones, and that alone made every start search in full.

## Decision

1. **Each session that `servo rpc` starts is a start** in the sense of ADR-0134: a new one, a stored one that no process
   runs, and a preview. Points 1 to 6 there hold unchanged, so the list only says where files are and can only say yes.
2. **`servo rpc` searches the whole project once the session is open**, on a thread of its own. When the session does not
   open, it does not search, and the next start searches in full.
3. **The host is told where the files are**, also after a search in full, and reads them and the trust store itself.
4. **The answer to a trust question searches in full**, as before. So do all other sessions, such as a second one in a
   terminal and those of agents.
5. **`project_dirs` that only names default folders changes nothing**, in a terminal either. ADR-0134 has every start
   search in full when config sets the key, because a plugin then opens files where a start does not look for new ones.
   When each entry is a folder that this plugin looks in without the setting, spelled as the default is, the plugin opens
   no more than it would by default, and the start looks there. With any other entry it still searches in full.

6. **The mark of a claim is written with a plain `fsync`.** This changes point 3 there, for terminals and apps. On macOS
   that leaves the mark in the drive's own cache, which saves the start about 14 ms. The search that ends a claim, and one
   that makes a list, still sync in full.

## Alternatives Considered

- **Only the first session that an app opens in each project.** The ones after it would be slow for no gain in safety,
  because each is followed by a search of its own.
- **Keep the last search in memory**, as [menus do](0139-menus-look-where-the-last-search-found-the-files.md). The first
  session after each start of the app would still wait, and nothing would look for new files afterwards.

## Consequences

- **Easier**: a session in a large trusted project opens nearly as fast as one in a small project.
- **Risk**: as in ADR-0134, a new trust file where a start opens nothing is asked about by the next start and not by this
  one. Nothing of it loads before that.
- **Risk**: a power cut within moments of a start can lose its mark. The next start then uses the list once more, and
  searches the project after that, so a new trust file is asked about one start later. A start still loads nothing that it
  has not checked.
- **Harder**: a session that is opened while the search after another one still runs in the same project searches in full.
