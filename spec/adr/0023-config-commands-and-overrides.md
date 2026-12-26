---
type: Architecture Decision Record
title: "ADR-0023: Config commands write the user file only, and -c is a per-invocation layer"
description: servo config and /config read and write only the user config file through a comment-preserving CST edit, report when a running servo applies each change, and -c adds a layer between the environment and the dedicated flags.
tags: [spec, adr]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-18T00:00:00Z" }
---

# ADR-0023: Config commands write the user file only, and -c is a per-invocation layer

**Status**: Accepted
**Date**: 2026-12-18
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md)
**Amended by**: [ADR-0101](0101-a-change-made-in-a-session-applies-at-once.md)

## Context

[ADR-0011](0011-config-shape-and-trust.md) layers config from the user file,
project `.servo.json` files, the environment, then CLI flags, and the only write
path was `<id>.disabled` from `servo plugin enable|disable`. Configuration
commands (`F89`) add `servo config get|set|list|unset|edit`, `/config` in the
terminal surface, and a per-invocation `-c key=value`, which is a new layer the
ADR-0011 list does not have.

## Decision

- **Reads and writes are the user file's.** `get` and `list` show what the user
  file holds, not the merged config: it is the file a `set` changes, and showing
  project or environment values beside it would blur which one a write moves. A
  project's `.servo.json` is never read or written by these commands.
- **A write keeps the file as the person wrote it.** One key is edited through
  jsonc-parser's CST (the crate already parses config; its `cst` feature is
  enabled), so comments, trailing commas, key order, and the mode survive.
  `edit` replaces the whole file from an editor's draft only while the file still
  holds what the draft was made from. Every write validates the whole candidate
  file on its own, with the plugins' settings, and a refusal leaves it untouched.
  The hand-written `<id>.disabled` editor stays as it is, and `<id>.disabled`
  through `servo config` goes through the plugin toggle with its refusals.
- **A write says when it applies, and applies nothing itself.** One table maps a
  key to `after /reload`, `next session`, or `restart`, from where the key is read.
  A key the table does not name is `restart`, so the answer can be late but never
  early. `/config` never applies a change to the running session: `/reload`
  (idle-only) already does that for what it rebuilds, so nothing reaches the
  executor or provider mid-turn.
- **`-c` is a layer between the environment and the dedicated flags.** Order:
  user < project < environment < `-c` < flags. It is the person's own command line,
  so it may set user-only keys and is not narrowed as a project is; a `SERVO_*`
  variable yields to a `-c` of the same key. It applies to every config read in the
  process (held process-wide, set once by the command line) and to nothing the
  session spawns.
- **The agent cannot use either.** Every `servo config` command and any `-c` are
  refused and hidden under `SERVO_BASH`: the config names endpoints and headers,
  and `-c sandbox.mode=none` would let a command widen its own sandbox.
- **Keys name segments, not strings.** A key is dot-separated; a segment holding a
  dot is a JSON string (`models."gpt-4.1"`) or bracketed (`models[gpt-4.1]`). A
  value is JSON when it parses and text otherwise.

## Alternatives Considered

### Show the merged config with each value's source

- **Why rejected:** owner decision. It explains a run better, but a listing of
  values a `set` cannot change is not what these commands are for.

### Apply a change live from `/config`

- **Why rejected:** it would duplicate `/reload`'s failure handling inside
  `/config` and could land mid-turn. Reporting the timing keeps one path that
  changes a running session.

### Parse and re-serialize the file

- **Why rejected:** it drops comments and reorders keys in a file people write by
  hand.

## Consequences

- **Easier:** the user file is editable from both surfaces and a script, with the
  same validation the next start would apply, and a one-off run needs no file edit.
- **Harder:** the timing table must follow the read sites; a key that moves from
  process start to session open has to move its row. Two JSONC editors coexist
  until the plugin toggle moves onto the CST writer.

## Related

[ADR-0011](0011-config-shape-and-trust.md) · [ADR-0017](0017-project-trust-store.md)
