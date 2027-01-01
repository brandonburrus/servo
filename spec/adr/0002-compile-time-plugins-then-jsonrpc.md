---
type: Architecture Decision Record
title: "ADR-0002: Compile-time Rust plugins now, JSON-RPC subprocess plugins later"
description: Compile-time Rust plugins now, JSON-RPC subprocess plugins later.
tags: [spec, adr]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# ADR-0002: Compile-time Rust plugins now, JSON-RPC subprocess plugins later

**Status**: Accepted
**Date**: 2026-12-08
**Deciders**: @brandonburrus
**Amended by**: [ADR-0103](0103-packages-in-the-formats-of-other-agents.md) · [ADR-0181](0181-a-plugin-from-outside-is-a-program-beside-its-session.md)

## Context

Servo is a plugin-based harness where even the TUI is a plugin. At first the only plugin author is the owner, writing Rust. Later plugins must be writable in Rust, Python, and TypeScript, in that order of preference. Rust has no stable ABI, so loading plugins at runtime means picking between ABI workarounds, a WASM runtime, or process isolation.

## Decision

Today, plugins are Rust crates implementing `servo-plugin-api`. They are compiled into the `servo` binary and toggled in config. Later (`F53`), an `external` plugin adapts subprocess plugins that speak JSON-RPC over stdio into the same registry.

## Alternatives Considered

### Dynamic libraries (`dylib` / `abi_stable`)
- **Pros**: Drop-in native plugins without rebuilding Servo.
- **Cons**: Unstable Rust ABI. Every plugin must be built with the same compiler and crate versions, or use `abi_stable`'s restricted types. A crash in a plugin crashes the host. Rust only.
- **Why rejected**: High fragility for a single-author project, and it does nothing for Python or TypeScript.

### WASM components now (wasmtime + WIT)
- **Pros**: Sandboxed, language-agnostic, a stable interface definition.
- **Cons**: A large runtime dependency. Async and streaming support in the component model is still maturing. Python and TypeScript toolchains for components are heavy. Plugins lose direct access to the host filesystem, network, and processes, which most Servo plugins need.
- **Why rejected**: Cost now for benefits (isolation, portability) that the terminal MVP does not need. Deferred, not excluded.

### Compile-time crates, then JSON-RPC subprocesses (chosen)
- **Pros**: Zero ABI risk. Full type checking. No runtime plugin loader before external plugins land. Subprocess plugins are language-agnostic, crash-isolated, and reuse the JSON-RPC conventions already in the dispatcher and `serve` protocols.
- **Cons**: Adding a Rust plugin means rebuilding Servo. Subprocess plugins pay IPC latency per hook call. External plugins cannot contribute providers, executors, or frontends.

## Consequences

- **Easier**: The plugin API can evolve quickly while there is one author. Everything is testable in one `cargo test`.
- **Harder**: Third parties cannot ship binary plugins before external plugins land. Hook-heavy external plugins add latency.
- **Follow-ups**: External plugin protocol (`F53`), with SDKs in the order Rust, Python, TypeScript; a plugin API semver policy (additive within a major version).

## Revisit When

- External plugin hook calls add more than 20ms p95 per turn in the owner's configuration.
- Distributing external plugins (dependencies, interpreters) becomes the main friction in plugin adoption. That would trigger the WASM evaluation.
- A plugin needs to contribute a provider, executor, or frontend from outside the binary.

## Related

[Plugin system](../tech/plugin-system.md) · [Protocols: external plugins](../tech/protocols.md#external-plugin-protocol) · [ADR-0006](0006-licensing.md) (MIT SDK)
