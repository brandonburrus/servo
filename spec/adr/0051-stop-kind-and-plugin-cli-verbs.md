---
type: Architecture Decision Record
title: "ADR-0051: Plugins tag a stop with a kind and declare their own CLI verbs"
description: "A hook stop carries an open stop kind that servo run maps to an exit code, and a plugin declares CLI verbs as manifest data served by a command handler, so the composition root stops knowing plugins by name."
tags: [spec, adr, plugins, cli, protocol]
status: draft
generated: { by: "claude-code/claude-sonnet-5-6", at: "2026-12-22T00:00:00Z" }
---

# ADR-0051: Plugins tag a stop with a kind and declare their own CLI verbs

**Status**: Proposed
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0046](0046-typed-plugin-contract-and-host-only-sdk-surface.md)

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

### CLI verbs

A plugin declares verbs as static manifest data, readable before any plugin
registers, and serves them with the `Command` trait it already uses.

```rust
// sdk/src/manifest.rs
#[non_exhaustive]
pub struct CliVerb {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub summary: &'static str,
    pub help: &'static str,
    pub access: CliAccess,
    pub subs: &'static [CliVerb],
    pub bare: Option<&'static str>,
}
pub enum CliAccess { Everyone, PersonOnly }
// Manifest gains `cli_verbs: &'static [CliVerb]` and `with_cli_verbs(..)`

// sdk/src/plugin.rs
pub fn cli_verb(&mut self, name: &'static str, handler: Arc<dyn Command>);

// sdk/src/command.rs
pub enum Caller { #[default] Agent, Person }
// Invocation gains `caller: Caller` and `with_caller(..)`
```

Core verbs are matched first, so a plugin cannot shadow one and weaken its
access. `Caller` defaults to `Agent`, so a missed assignment withholds rather
than exposes.

Only `servo skill` moves to this seam. `usage` needs core's session listing,
`mcp` edits config and records approvals, `sandbox` reports host config,
`secret` owns terminal input, and `--worktree` is a flag of `run`.

## Consequences

- No log schema bump: old logs read the new fields as absent and old readers
  ignore them.
- A plugin that builds or matches either `Stop` variant without `..` has to
  change.
- A hook fault that stops a turn exits 1, where today most exit 0. A script that
  relied on 0 changes.
- `servo skill` argument errors and its plugin-off message change wording.
- The seam has one consumer. It was chosen over a smaller fix in the budgeting
  crate alone.

## Related

- [ADR-0029](0029-publish-the-budgeting-plugin.md): the budgeting plugin.
- [ADR-0052](0052-sdk-contract-shape.md): the rest of the contract changes.
