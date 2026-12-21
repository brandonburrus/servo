---
type: Architecture Decision Record
title: "ADR-0006: FSL-1.1-MIT for the core, MIT for the plugin SDK and protocol"
description: FSL-1.1-MIT for the core, MIT for the SDK and protocol.
tags: [spec, adr]
status: deprecated
superseded_by: 0010-publishable-crates.md
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:26:31Z" }
---

# ADR-0006: FSL-1.1-MIT for the core, MIT for the plugin SDK and protocol

**Status**: Superseded by [ADR-0010](0010-publishable-crates.md)
**Date**: 2026-12-08
**Deciders**: @brandonburrus
**Superseded by**: [ADR-0010](0010-publishable-crates.md)

## Context

Servo is a personal project with source on GitHub. The owner wants the code visible and usable by others for non-competing purposes, without letting someone repackage the harness as a competing commercial product right away. Plugin authors, including the owner's own future external plugins, need a license with no friction for SDK and protocol code.

## Decision

`servo-core`, `servo-cli`, `servo-tui`, the built-in plugins, and the tooling are licensed under the Functional Source License 1.1 with MIT future license (FSL-1.1-MIT): each release converts to MIT two years after publication. `servo-protocol`, `servo-plugin-api`, and the example plugin are MIT from the start.

## Alternatives Considered

### PolyForm Noncommercial
- **Pros**: Simple, and blocks all commercial use.
- **Cons**: It also blocks commercial *users* (anyone using Servo at work), and it never converts to open source.
- **Why rejected**: Too restrictive for the intended "use it freely, don't compete" stance.

### Business Source License (BSL 1.1)
- **Pros**: Well known, and converts to open source after a delay.
- **Cons**: Each licensor writes their own "Additional Use Grant", which creates ambiguity. The default change date is up to four years away.
- **Why rejected**: FSL is a standardized, shorter (two-year) variant of the same idea.

### AGPL-3.0 + CLA
- **Pros**: OSI-approved. Strong copyleft deters closed forks.
- **Cons**: Does not stop competing hosted offerings that comply with the AGPL. A CLA adds contributor friction. Some companies ban AGPL entirely.
- **Why rejected**: It does not match the actual goal (no competing product), and it adds overhead.

### Private repository
- **Pros**: Maximum control.
- **Cons**: No sharing, no feedback, no public plugin ecosystem.
- **Why rejected**: The owner wants the source visible.

### FSL-1.1-MIT core + MIT SDK (chosen)
- **Pros**: Permits all non-competing use, including commercial use at work. Converts to MIT after two years. Plugin authors depend only on MIT crates.
- **Cons**: Not OSI-approved, so some contributors and distributions avoid it. "Competing use" is a judgment call. Mixed licenses need per-crate `LICENSE` files and an automated check.

## Consequences

- **Easier**: Plugins can use any license. The protocol can be implemented by others freely.
- **Harder**: Moving code between MIT and FSL crates needs care. Contributions to the core likely need a lightweight inbound license statement.
- **Follow-ups**: A `LICENSE` file per crate, `license` fields in each `Cargo.toml`, and a license check (`cargo deny`, run by `task deny`).

## Revisit When

- Outside contributors appear and cite the license as a blocker.
- Servo is offered as part of a commercial product by the owner, which changes the competing-use calculus.

## Related

[Tech spec: Workspace and crates](../ARCHITECTURE.md#workspace-and-crates) · [ADR-0002](0002-compile-time-plugins-then-jsonrpc.md)
