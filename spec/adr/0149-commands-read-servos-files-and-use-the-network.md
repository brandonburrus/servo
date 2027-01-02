---
type: Architecture Decision Record
title: "ADR-0149: A sandboxed command reads Servo's own files, and the network is open by default"
description: The macOS sandbox keeps commands from writing outside the project and from reading keys and logins. It no longer hides Servo's config and history, or closes the network unless somebody asks for that.
tags: [spec, adr, sandbox, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-29T00:00:00Z" }
---

# ADR-0149: A sandboxed command reads Servo's own files, and the network is open by default

**Status**: Accepted
**Date**: 2026-12-29
**Deciders**: @brandonburrus
**Amends**: [ADR-0015](0015-macos-containment-policy-and-egress.md), [ADR-0087](0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md)
**Amended by**: [ADR-0193](0193-commands-use-the-owners-logins-without-holding-them.md)

## Context

The sandbox interrupted the owner often, for commands that did no harm. In 44 of the owner's sessions, 8 commands were asked about. A read was refused
in 6 of them: 4 read Servo's own files, such as its config or an automation, and 2 read `~/.ssh/config`, which git does before it looks up a host.
Without a network, nothing could be installed or fetched either.

By [the security position](../SECURITY.md#when-servo-may-interrupt), a question that is nearly always answered yes is a defect.

## Decision

The owner chose this from three proposals, with its risk named: **a misled command can send any file that it can read to a stranger.**

1. **A command reads what Servo keeps, unless it holds a secret or reaches a running session.** So config, trust records, sessions, usage, history,
   logs, automations, and memory are readable. Stored secrets, sockets, locks, deleted sessions, and the data of Agent Plugins stay closed.
2. **It writes none of it**, whatever it is granted, because Servo acts on these files outside the sandbox.
3. **Of `~/.ssh` it reads `config`, `known_hosts`, and public keys.** Private keys stay closed, so Git over SSH is still asked about.
4. **The network mode is `open` when nobody set one.** Host rules without a mode mean `allowlist`, for a project's too, since they would
   mean nothing in an open network.
5. **`sandbox.read_deny` can close again** what the first and the third point opened.
6. **The script of an automation reads and reaches no more than before.** It runs with nobody there, on what strangers wrote.
7. **A run that a stranger can have a say in has no network**, whatever the config allows. It is the one case where somebody else chooses what the
   model reads, and nobody watches.
8. **Package caches can be written while the network is open.** Each tool gets a cache in Servo's home that nothing outside the sandbox uses. Cargo gets none:
   a build reads the crates that are there, and fetching a new one is asked about, once for all it needs.
9. **`read_deny` names more by default**: the logins of more tools, the histories of prompts, and the folders of browsers.
10. **While the network is open, a command can ask macOS whether a certificate is genuine.** `gh`, Go, pip, and the `curl` of macOS need it for HTTPS.
    The service that answers runs outside the sandbox and may fetch certificate data, so it is closed in the other modes.

## Alternatives Considered

- **Open the reads only.** Nearly all of the questions go, and nothing can be sent. Installing and fetching would still be refused.
- **Allow a list of package registries.** Every list lacks somebody's host, programs that know no proxy fail, and a registry takes uploads too.
- **Close only Servo's config and memory.** The config was the file asked about first.
- **Open the owner's package caches**, such as `~/.npm`. An MCP server that starts with `npx` runs what it finds there, outside the sandbox.
- **Give Cargo a home of its own too.** A project built with two homes compiles everything again at each change between them.
- **Let commands fill Cargo's registry.** No question for a new crate, and the owner's own builds use the same files.
- **Close the network for every automation.** Most are started by the owner's own schedule or repository, and need `gh`.
- **Open `~/.ssh` whole.** Git over SSH would work, and so would sending the keys.

## Consequences

- Reading and sending are both open, so what `read_deny` and the protected paths name is all that keeps a file from leaving. A login
  that is kept elsewhere can be read and sent.
- A command can read the memory and the sessions of other projects.
- A command can listen on a port and reach local servers without a question, as `open` always allowed. The rules of
  [ADR-0087](0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md) hold in `off` and `allowlist`.
- A run of an automation has the network too, unless a stranger can have a say in it. Such a run cannot push, comment, or install by itself.
- What writes elsewhere is still asked about: a new crate, pnpm, Gradle, Maven, and whatever installs a program, such as `cargo install`.
- Whoever wants the earlier network sets `sandbox.network.mode` to `off`. A project can do so for itself.

## Related

- Deliverable `F213` · [Executors](../tech/executors.md#macos-containment) · [Security](../SECURITY.md)
