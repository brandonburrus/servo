---
type: Architecture Decision Record
title: "ADR-0002: Compile-time Rust plugins now, JSON-RPC subprocess plugins in M1"
description: Compile-time Rust plugins now, JSON-RPC subprocess plugins later.
tags: [spec, adr]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:26:31Z" }
---

# ADR-0002: Compile-time Rust plugins now, JSON-RPC subprocess plugins in M1

**Status**: Proposed
**Date**: 2026-12-08
**Deciders**: @brandonburrus

## Context

servo is a plugin-based harness where even the TUI is a plugin. In M0 the only plugin author is the owner, writing Rust. Later plugins must be writable in Rust, Python, and TypeScript, in that order of preference. Rust has no stable ABI, so loading plugins at runtime means picking between ABI workarounds, a WASM runtime, or process isolation.

## Decision

In M0, plugins are Rust crates implementing `servo-plugin-api`. They are compiled into the `servo` binary and toggled in config. In M1, an `external` plugin adapts subprocess plugins that speak JSON-RPC over stdio into the same registry.

## Alternatives Considered

### Dynamic libraries (`dylib` / `abi_stable`)
- **Pros**: Drop-in native plugins without rebuilding servo.
- **Cons**: Unstable Rust ABI. Every plugin must be built with the same compiler and crate versions, or use `abi_stable`'s restricted types. A crash in a plugin crashes the host. Rust only.
- **Why rejected**: High fragility for a single-author project, and it does nothing for Python or TypeScript.

### WASM components now (wasmtime + WIT)
- **Pros**: Sandboxed, language-agnostic, a stable interface definition.
- **Cons**: A large runtime dependency. Async and streaming support in the component model is still maturing. Python and TypeScript toolchains for components are heavy. Plugins lose direct access to the host filesystem, network, and processes, which most servo plugins need.
- **Why rejected**: Cost now for benefits (isolation, portability) that M0 does not need. Deferred, not excluded.

### Compile-time crates, then JSON-RPC subprocesses (chosen)
- **Pros**: Zero ABI risk. Full type checking. No runtime plugin loader in M0. Subprocess plugins are language-agnostic, crash-isolated, and reuse the JSON-RPC conventions already in the dispatcher and `serve` protocols.
- **Cons**: Adding a Rust plugin in M0 means rebuilding servo. Subprocess plugins pay IPC latency per hook call. External plugins cannot contribute providers, executors, or frontends.

## Consequences

- **Easier**: The plugin API can evolve quickly while there is one author. Everything is testable in one `cargo test`.
- **Harder**: Third parties cannot ship binary plugins for M0. Hook-heavy external plugins add latency.
- **Follow-ups**: External plugin protocol (M1), with SDKs in the order Rust, Python, TypeScript; a plugin API semver policy (additive after M0).

## Revisit When

- External plugin hook calls add more than 20ms p95 per turn in the owner's configuration.
- Distributing external plugins (dependencies, interpreters) becomes the main friction in plugin adoption. That would trigger the WASM evaluation.
- A plugin needs to contribute a provider, executor, or frontend from outside the binary.

## Related

[Plugin system](../tech/plugin-system.md) · [Protocols: external plugins](../tech/protocols.md#external-plugin-protocol) · [ADR-0006](0006-licensing.md) (MIT SDK)
