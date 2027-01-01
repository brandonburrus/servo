---
type: Architecture Decision Record
title: "ADR-0179: Three crates where the SDK was one"
description: The messages, the contract for harness plugins, and the types for agents in code each get a crate of their own, because each has its own readers and two of them will exist in other languages.
tags: [spec, adr, sdk, plugin, protocol]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0179: Three crates where the SDK was one

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Supersedes**: [ADR-0047](0047-feature-gated-sdk-crate.md)
**Amends**: [ADR-0010](0010-publishable-crates.md) · [ADR-0170](0170-agents-in-code-run-servo-over-rpc.md)

## Context

`servo-agent-sdk` served two kinds of developer. One writes a harness plugin, which Servo loads. The other builds an agent into a
program of their own, and there the program starts Servo. They share the messages and nothing else. Features kept the code apart,
but not the documentation, the name, or the version: a page for one named types of the other, and `cargo add servo-agent-sdk`
gave a developer of agents the contract for plugins.

## Decision

1. **`servo-agent-protocol`** has the messages and the data in them, for whoever reads or writes Servo's wire form. No runtime, no
   plugin contract.
2. **`servo-agent-plugin-sdk`** has what a harness plugin is written against. It re-exports the protocol, and a plugin depends on
   this crate alone.
3. **`servo-agent-sdk`** is for agents in code only. Its types are at the root of the crate, without the feature `agent`.
4. **All three are MIT.** Features stay for what costs a dependency or is for the host.

The owner decided the split and the names on 2027-01-01.

## Alternatives Considered

- **Stay with features.** It saves two crates. It keeps two products under one name, which is worse once each exists in other languages.
- **Two crates, with the messages in the plugin SDK.** The SDK for agents would depend on the contract for plugins for its messages.
- **Two crates, each with its own copy of the messages.** The copies drift, and the compiler does not see it.

## Consequences

- **Every harness plugin changes the name of its crate**, and every program with an agent drops `::agent` from its paths.
- **Two more crates are published**, and a release reserves their names first.
- **The boundary is real.** A type of the protocol is `#[non_exhaustive]` for the plugin SDK too, so each needs a constructor.
- **What a message needs to be written lives with it.** A module that had messages and behavior is now two, one in each crate.

## Related

[Crate features](../tech/plugin-system.md#crate-features) · [Building agents in code](../tech/agent-sdk.md) · [Protocols](../tech/protocols.md)
