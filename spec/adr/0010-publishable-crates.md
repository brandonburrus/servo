---
type: Architecture Decision Record
title: "ADR-0010: Publish under the servo-agent prefix, with the SDK as one MIT crate"
description: Publish crates under the servo-agent prefix, with one MIT SDK crate, and keep the CLI's binary named servo.
tags: [spec, adr]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T00:00:00Z" }
---

# ADR-0010: Publish under the servo-agent prefix, with the SDK as one MIT crate

**Status**: Accepted
**Date**: 2026-12-13
**Deciders**: @brandonburrus
**Supersedes**: [ADR-0006](0006-licensing.md)
**Amended by**: [ADR-0179](0179-three-crates-where-the-sdk-was-one.md)

## Context

ADR-0006 fixed the license split but left the published names and the shape of
the SDK for later, and every crate was called `servo-*` and marked `publish =
false`. Publishing now needs names, because `servo` on crates.io is Mozilla's
Servo browser engine: a crate called `servo` cannot be claimed, and a crate
called `servo-core` reads as part of that project. Someone installing this has
to be able to run `cargo install <something>` and get a binary they expect.

The split also needed revisiting on its own terms. ADR-0006 named two MIT
crates, `servo-protocol` and `servo-plugin-api`. They have no public name in
common — the merge below verified it — and both are only ever consumed together,
by the same plugin author, from the same version. Two published crate names that
must be versioned in lockstep and cannot be used apart is a cost paid for
nothing.

## Decision

At this decision, publish the initial set under the **`servo-agent`**
prefix, in dependency order:

| Crate | License | What it is |
|---|---|---|
| `servo-agent-sdk` | MIT | Wire types and the plugin contract, merged from the two former MIT crates |
| `servo-agent-core` | FSL-1.1-MIT | The harness: loop, sessions, command runtime, prompt, built-in provider and executor |
| `servo-agent-tui` | FSL-1.1-MIT | The terminal frontend plugin |
| `servo-agent` | FSL-1.1-MIT | The CLI, whose `[[bin]]` is still named `servo` |

The current published set and its order are derived from the manifests under
[ADR-0042](0042-published-set-from-manifests.md).

`cargo install servo-agent` therefore installs a binary called `servo`, with the
terminal frontend included: the CLI's `tui` feature is **default-on**, and the
TUI stays a separate crate so a build without it never compiles ratatui or
crossterm.

The SDK is one crate at `sdk/`, with the former plugin-API modules at its root
and the former protocol modules under `sdk::protocol`, re-exported from the root
so a plugin author writes `servo_agent_sdk::Event` and `servo_agent_sdk::Plugin`
without caring where either was filed. The palette moves into it, from the TUI:
it is the terminal's colour vocabulary, but it describes the wire's roles, has
no ratatui in it, and a second frontend needs it as much as the first does.
Moving FSL code into the MIT crate relicenses it, which is exactly why this ADR
records the move rather than treating it as a directory rename.

The test-only and unshipped crates are named with the same prefix —
`servo-agent-testkit`, `servo-agent-fixture-plugin`, `servo-agent-e2e`,
`servo-agent-plugin-jobs` — so the workspace has one naming rule rather than a
published set and an unrelated one behind it. They stay `publish = false`.

Nothing is published by this decision and no publish flags are set here. The
crates above now carry `publish = true`; the release mechanism is
[ADR-0012](0012-publish-releases-with-oidc.md).

## Alternatives Considered

### Keep two MIT crates, `servo-agent-protocol` and `servo-agent-plugin-api`
- **Pros**: No merge, no relicensing, no rewritten imports.
- **Cons**: Two published names that are always used together and must be versioned in lockstep, and a plugin author has to learn which of the two exports what.
- **Why rejected**: The split buys a separation nobody consumes. One crate is one name, one version, and one place to look.

### Name the CLI crate `servo-agent` and the harness `servo-agent-lib`
- **Pros**: Keeps the unqualified namespace for the thing users install.
- **Cons**: `-lib` says nothing about what the crate is, and the harness is the crate an embedder depends on, not an implementation detail of the CLI.
- **Why rejected**: `-core` names the role, which is what the other plugins are named against.

### Fold the TUI into the CLI crate
- **Pros**: One fewer published name.
- **Cons**: Every headless install builds ratatui and crossterm, and the plugin boundary becomes a flag inside one crate rather than a seam between two.
- **Why rejected**: The frontend-removability invariant is worth more than a name. `servo-agent-core` must still build with nothing linked.

### Publish a `servo-agent` facade over `servo-agent-core`
- **Pros**: A short name for embedders.
- **Cons**: A published name whose only content is re-exports, and the CLI needs that exact name for the binary.
- **Why rejected**: The CLI owns the name, and the facade adds a crate version to track for no behaviour.

## Consequences

- **Easier**: One dependency for plugin and embedder authors, one version, and an install command that matches the binary. The published set is defined by the workspace manifests in dependency order.
- **Harder**: The MIT/FSL boundary now runs between the SDK and the core rather than between several crates, so a type that both sides need has to be argued into the SDK. `task deps:rule` enforces one allowed dependency for plugins, not two.
- **Follow-ups**: Versions move to `0.1.0` workspace-wide with matching requirements on the path dependencies, and a frontend-free build (`--no-default-features`) joins the fast check so the invariant is held by the gate rather than by reading manifests.

## Revisit When

- An external plugin needs a type that lives in the core, which is the signal the SDK boundary is drawn in the wrong place.
- A second frontend appears, which tests whether the palette and the surface traits really are frontend-neutral.
- A published name or version is rejected by the registry for a reason not anticipated here.

## Related

[ADR-0006](0006-licensing.md) · [ADR-0012](0012-publish-releases-with-oidc.md) · [Tech spec: Workspace and crates](../ARCHITECTURE.md#workspace-and-crates) · [Roadmap: S452](../ROADMAP.md)
