---
type: Architecture Decision Record
title: "ADR-0117: The experimental block mirrors the config, and a build ignores what it does not take there"
description: Settings under experimental apply as if they were at the root, which wins over them, and one that a build refuses is left out instead of stopping it.
tags: [spec, adr, config]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0117: The experimental block mirrors the config, and a build ignores what it does not take there

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md)

## Context

Servo refuses a setting it does not know, so that a typo does nothing silently. The owner runs a released Servo and builds of features in
progress over one `~/.servo/config.json`. A setting that a feature adds made the released Servo refuse to start. `experimental` was accepted
and never read, so it could not help.

## Decision

1. **`experimental` holds the same settings as the root of the file**, except another `experimental`. Each applies as if it were at the root.
2. **The root wins**, key by key, within one layer: the user config, or `-c`. The layers keep their order.
3. **What a build does not take there is ignored**: a key it does not know, and a value it refuses. The check is the one a config write gets,
   core's and every plugin's. The block is tried whole, and then key by key. A provider whose `api` or `preset` is refused is ignored whole,
   because the rest of it would be asked over the default API.
4. **`servo doctor` lists what was ignored.** A start says nothing, since ignoring is what the block is for.
5. **It stays user-only**, so a project cannot use it to get around trust.
6. **A setting of an unreleased feature works only there.** It is refused at the root and is not in the published schema until the release.

## Alternatives Considered

- **Ignore unknown keys everywhere.** A typo at the root would do nothing silently, which [ADR-0011](0011-config-shape-and-trust.md) rules out.
- **Ignore only unknown keys, and refuse a bad value.** A new value of an old setting, such as a new provider API, would still stop an older build.
- **Decide by the published JSON Schema.** It is looser than the loader on purpose ([ADR-0077](0077-generated-config-schema.md)), so what it
  lets through could still stop a build.

## Consequences

- One file serves every build, and moving a setting to the root when its feature is released is optional.
- A security setting under `experimental` can be ignored without a word at the start, so the docs say to keep those at the root.
- A block that a build does not take whole costs one check of the plugins' settings for each key in it. The last answers are kept.

## Related

- [Configuration](../tech/config.md#experimental-settings)
