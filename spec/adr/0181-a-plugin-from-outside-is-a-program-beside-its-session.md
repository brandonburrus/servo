---
type: Architecture Decision Record
title: "ADR-0181: A plugin from outside is a program beside its session"
description: Whoever writes a harness plugin does not compile Servo. A plugin is a program that joins a session over JSON-RPC, runs with the owner's rights, and comes with the SDK that Servo has.
tags: [spec, adr, plugin, sdk, protocol, security]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0181: A plugin from outside is a program beside its session

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0002](0002-compile-time-plugins-then-jsonrpc.md)
**Amended by**: [ADR-0185](0185-a-plugin-says-what-it-adds-before-it-runs.md)

## Context

A harness plugin had to be a Rust crate that is compiled into Servo. [ADR-0002](0002-compile-time-plugins-then-jsonrpc.md) put off
plugins that are programs, and drafted a protocol for them that mirrors the Rust traits, with one process for each Servo. The
owner wants anybody to be able to do from outside what a built-in plugin does, in TypeScript first, written like an extension of
the Copilot SDK.

## Decision

1. **A plugin is a program for one session**, which its agents share. Servo starts it, and it calls `joinSession` with all that it adds.
2. **The messages are made for it and do not mirror the traits.** They are in `protocol/src/plugins.rs`, as JSON-RPC over standard input
   and output. Tools and hooks have the messages of an [agent in code](0170-agents-in-code-run-servo-over-rpc.md), and the same code answers both.
3. **It runs outside the sandbox with the owner's rights**, as a built-in plugin does. Only the owner can name one. A project cannot, and
   neither can a command of the model.
4. **Servo brings the SDK**, and puts the one of its own version beside the plugin. So the two always speak the same version of the
   protocol, which is checked all the same and has no older versions to keep up.
5. **Servo starts a program again only when its files are as they were.** A command of the model can write where the plugin is, and the
   owner decides with `/reload` whether what is there now may run.

The owner decided that plugins can do all that built-in ones do, the languages, and the model for the API on 2027-01-01.

## Alternatives Considered

- **The protocol of the draft.** A plugin would declare a manifest and answer one method for each method of a trait. Each trait that changes
  breaks plugins in every language, and the SDK in TypeScript would read like Rust.
- **One process for all sessions.** It saves memory, about 60 MB with Node. Each session is a process of its own already, so this needs a
  server that outlives them, and every call would name its session.
- **WebAssembly.** As in ADR-0002: the plugins that people want to write need the network, files, and packages from npm.
- **Inside the sandbox.** Most plugins talk to a service or read a token. A sandbox with holes for each of those promises more than it holds.

## Consequences

- **Each session with plugins has one process more for each of them**, which takes about 40 ms to start with Node.
- **A plugin is as much to be trusted as any program that somebody runs.** The guide says so first.
- **Providers, sandboxes, and context policies from outside** need messages of their own, and come later.

## Related

[Plugins that are programs](../tech/plugin-system.md#plugins-that-are-programs) · [Protocol](../tech/protocols.md#external-plugin-protocol) · `F53` · `F85`
