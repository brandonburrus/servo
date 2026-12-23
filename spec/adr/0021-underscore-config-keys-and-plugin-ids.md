---
type: Architecture Decision Record
title: "ADR-0021: Config keys and plugin ids use underscores"
description: Plugin ids become underscore-joined words because a plugin id is a top-level config key, and every other config key is underscore-separated.
tags: [spec, adr, config]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-17T00:00:00Z" }
---

# ADR-0021: Config keys and plugin ids use underscores

**Status**: Accepted
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md)

## Context

[ADR-0011](0011-config-shape-and-trust.md) made every plugin a top-level config
entry keyed by its plugin id, so the id is a config key. Every other config key
is underscore-separated (`api_key_env`, `hook_timeout_s`, `deny_behavior`), but
`Manifest::is_valid_id` accepted only hyphen-joined words
(`^[a-z][a-z0-9]*(-[a-z0-9]+)*$`) and refused underscores. A multi-word plugin
such as the planned repository context plugin could only be configured under a
hyphenated key (`agent-files`), the one such key in the spec, and a plugin's own
block would read differently from the rest of the file.

## Decision

Config keys and plugin ids are lower-case words joined by single underscores.

- **Id shape:** `Manifest::is_valid_id` accepts `^[a-z][a-z0-9]*(_[a-z0-9]+)*$`,
  2 to 32 characters, and refuses hyphens. This is already implemented in
  `sdk/src/manifest.rs`, and the host's refusal message says "lower case words
  joined by underscores".
- **Config rule:** every config key, including plugin ids and the keys inside a
  plugin's block, uses underscores. This is stated once in the
  [config spec](../tech/config.md) and the
  [plugin system spec](../tech/plugin-system.md).
- **Unchanged:** command names, slash names, aliases, and frontend ids stay
  hyphenated (`mcp-<server>`, `/quit`). A person types them on a command line,
  where an underscore is harder to reach and `PATH` programs are conventionally
  hyphenated; a config key is only ever typed in an editor. Crate and directory
  names stay kebab-case as Cargo requires, so the `context_files` plugin lives
  in `plugins/context-files/` as `servo-agent-plugin-context-files`.
- **Breaking SDK contract:** `servo-agent-sdk` is the MIT crate third parties
  build against, so narrowing the accepted id set is a breaking change to it,
  recorded as `feat(plugin)!`. It affected no shipped id: every built-in id
  (`core`, `headless`, `tui`, `jobs`, `secrets`, `sandbox`) is a single word, and
  no external plugin exists before the subprocess host (`F53`).

## Alternatives Considered

### Keep hyphens and name the plugin `context-files`

- **Pros:** No SDK change.
- **Cons:** The config block would be the only hyphenated key beside
  underscore-separated neighbours, and the spec would carry a permanent exception.
- **Why rejected:** The owner's rule is that config keys use underscores, and the
  rule is cheapest to adopt while no multi-word id has shipped.

### Accept both separators

- **Pros:** Existing hyphenated ids, had any shipped, keep working.
- **Cons:** `context-files` and `context_files` would be two spellings of one
  plugin, so `servo plugin enable` and `<id>.disabled` must pick or normalize,
  and a collision check has to compare normalized forms.
- **Why rejected:** No shipped id needs the compatibility, and two spellings add
  a normalization rule for nothing.

### Map a hyphenated id to an underscore config key

- **Pros:** Ids stay hyphenated, config keys stay underscored.
- **Cons:** Two names for one thing, and `servo plugin ls` and the config file
  would disagree.
- **Why rejected:** The id is the config key by [ADR-0011](0011-config-shape-and-trust.md);
  a mapping reintroduces the indirection that decision removed.

## Consequences

- **Easier:** A multi-word plugin reads like the rest of the config, and one rule
  covers every key.
- **Harder:** Two separators coexist: underscores for config keys and plugin ids,
  hyphens for typed names. The boundary is stated in the config and plugin
  system specs so it is not rediscovered per plugin.
- **Follow-ups:** `F48` ships the first multi-word id, `context_files`.
  [ADR-0022](0022-publish-the-context-files-plugin.md) covers publishing it.

## Revisit When

- A typed name (command, slash, or frontend id) needs to double as a config key.
- An external plugin ecosystem already uses hyphenated ids when the subprocess
  host (`F53`) lands.

## Related

[ADR-0002](0002-compile-time-plugins-then-jsonrpc.md) · [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0022](0022-publish-the-context-files-plugin.md) · [Tech spec: Configuration](../tech/config.md) · [Tech spec: Plugin system](../tech/plugin-system.md) · [Roadmap: F48](../ROADMAP.md)
