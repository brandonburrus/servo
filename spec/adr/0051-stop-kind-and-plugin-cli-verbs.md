---
type: Architecture Decision Record
title: "ADR-0051: Plugins tag a stop with a kind; CLI verbs stay built in"
description: "A hook stop carries an open stop kind that servo run maps to an exit code; plugin-declared CLI verbs are not built, and the built-in verb table stays the only gate on what the model may run."
tags: [spec, adr, plugins, cli, protocol]
status: stable
generated: { by: "claude-code/claude-sonnet-5-6", at: "2026-12-22T00:00:00Z" }
---

# ADR-0051: Plugins tag a stop with a kind; CLI verbs stay built in

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0029](0029-publish-the-budgeting-plugin.md) · [ADR-0046](0046-typed-plugin-contract-and-host-only-sdk-surface.md)

## Context

`ARCH-24` in the [code review](../CODE_REVIEW.md): the CLI's composition root
hard-codes plugin knowledge. `servo run` exits 4 only when the stopping plugin is
`budgeting`, picks its hint by matching the text of the budgeting plugin's stop
reason, and a hook fault from any other plugin exits 0, which reads as success.
`servo skill` is wired into the CLI although a plugin owns it.

## Decision

### Stop kind

`StoppedBy` gains an optional kind and hint, both omitted from the log when
absent. The kind is an open string, like `ErrorKind`.

```rust
// sdk/src/protocol/event.rs
#[serde(transparent)]
pub struct StopKind(String);
impl StopKind {
    pub const LIMIT: &'static str = "limit";
    pub const HOOK_FAULT: &'static str = "hook_fault";
    pub fn new(kind: impl Into<String>) -> Self;
    pub fn as_str(&self) -> &str;
}

pub struct StoppedBy {
    pub plugin: String,
    pub reason: String,
    pub kind: Option<StopKind>,
    pub hint: Option<String>,
}
```

The `Stop` variants of `TurnStartAnswer` and `ModelRequestAnswer` gain the same
two optional fields and a `stop_for(kind, reason, hint)` constructor.

`servo run` maps the kind, not the plugin:

| Kind | Exit |
|---|---|
| `limit` | 4, for any plugin |
| `hook_fault` | 1 |
| none or unknown | 0 |

### CLI verbs are not moved behind a plugin seam

A `Registry::cli_verb` seam was designed, with verbs declared as manifest data
and served by a `Command`. It is not built. Only `servo skill` would have used
it, and it would have let plugin-declared entries into the table that decides
what the model's bash may run. The verb table in the CLI stays the single,
build-time source for verbs and their access, and `servo skill` stays in it.

Revisit when a second plugin needs a CLI verb of its own.

## Consequences

- No log schema bump: old logs read the new fields as absent and old readers
  ignore them.
- A plugin that builds or matches either `Stop` variant without `..` has to
  change.
- A hook fault that stops a turn exits 1, where today most exit 0. A script that
  relied on 0 changes.
- The CLI still names `skill`, `usage`, `mcp`, `sandbox`, `secret`, and
  `worktree`: that part of `ARCH-24` is an accepted limit.

## Related

- [ADR-0029](0029-publish-the-budgeting-plugin.md): the budgeting plugin.
- [ADR-0052](0052-sdk-contract-shape.md): the rest of the contract changes.
