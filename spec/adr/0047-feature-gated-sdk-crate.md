---
type: Architecture Decision Record
title: "ADR-0047: Feature-gated SDK crate"
description: "The single MIT SDK crate is split by cargo features so protocol-only consumers compile without the plugin runtime, pricing, palette, or process implementation."
tags: [spec, adr, sdk, plugin]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T15:00:00Z" }
---

# ADR-0047: Feature-gated SDK crate

**Status**: Superseded by [ADR-0179](0179-three-crates-where-the-sdk-was-one.md)
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amends**: [ADR-0010](0010-publishable-crates.md)
**Superseded by**: [ADR-0179](0179-three-crates-where-the-sdk-was-one.md)

## Context

The plugin dependency rule keeps every plugin on one MIT crate, `servo-agent-sdk`
([ADR-0010](0010-publishable-crates.md)). That crate also held implementation
that only terminal surfaces, the host, or pricing consumers need: the
host-process executor with its `nix` and tokio process/network dependencies,
model pricing arithmetic, terminal palette resolution, and host-only
construction (ARCH-6 from the 2026-12-19 code review). A JSON-RPC client, schema tool, or
log reader had no way to depend on the wire types without compiling all of it.

Splitting the crate into several would reopen ADR-0010 and the plugin dependency
rule, so this decision keeps one crate and separates its surface with cargo
features.

## Decision

`servo-agent-sdk` exposes these features:

- `protocol` — the wire types and `Error`/`ErrorCode`/`ErrorEnvelope`. It depends
  only on serde and carries no async runtime, plugin, or process support.
  Consumers that only read or write the wire form use
  `default-features = false, features = ["protocol"]`.
- `plugin` (default) — the plugin contract and in-process seams: hooks, commands,
  frontends, sessions, providers, registry, redaction, paths, and manifests.
  It implies `protocol` and includes the semantic theme data (`Theme`, `Role`,
  `Paint`) because frontends and plugin administration pass those types.
- `host` — the host-only construction surface (implies `plugin`).
- `process` — `ProcessExecutor` on Unix (implies `plugin`; adds `nix` and tokio
  process/network features).
- `pricing` — `Pricing`, `PriceTable`, and the catalog types (implies `plugin`).
- `palette` — resolving a `Theme` for the terminal, including `NO_COLOR` and
  colour-depth detection (implies `plugin`; the pure theme tables stay in
  `plugin`).
- `schema` — `JsonSchema` derives for the protocol types (implies `protocol`).
- `testing` — the SDK test harness fakes for plugins (implies `plugin`). It
  exports `FakeSession`, `FakeManager`, and `FakeTurn`, so a plugin's own tests can
  drive a session without depending on `servo-agent-testkit` or core
  (ARCH-12 from the 2026-12-19 code review). The fakes do not fold event logs themselves:
  the host or test harness passes a `Fold` function, and the real implementation
  is `servo_agent_core::fold`.

Each consumer declares the features it uses. The host and CLI enable `host`,
`palette`, and `pricing`; the terminal frontend enables `palette`; the sandbox
plugin and fixture executor enable `process`; the budgeting plugin enables
`pricing`.

## Alternatives Considered

- **Split into `servo-agent-protocol` and helper crates:** rejected; it reopens
  ADR-0010 and the published set and dependency-rule invariant for a compile-time
  and dependency-weight win one crate with features already gives.
- **Always compile pricing and process but hide them behind modules:** rejected;
  hiding items does not remove `nix`, tokio process/network features, or the
  palette environment reads from consumers that only need the protocol.

## Consequences

- Protocol-only consumers compile the wire types without the plugin runtime.
- A feature combination must compile on its own; tests cover `protocol` alone
  and the plugin contract without optional implementation features.
- `servo-agent-sdk` remains one published MIT crate, and plugins still depend
  only on it.
- Plugins can use the SDK's in-process session fakes in their tests without
  adding a core dependency, and the fake keeps no folding logic of its own.
