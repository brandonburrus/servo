---
type: Architecture Decision Record
title: "ADR-0082: The Mac app is native, and every app reaches Servo through servo rpc"
description: The desktop app on macOS is written in Swift instead of Tauri, Linux and Windows share the web interface, no app links Servo's crates, and the rules that turn events into a conversation move from the terminal into the session's host.
tags: [spec, adr, desktop, protocol]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0082: The Mac app is native, and every app reaches Servo through servo rpc

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0005](0005-process-per-session.md) · [ADR-0050](0050-accepted-review-risks.md) · [ADR-0081](0081-release-binaries-built-in-ci.md)
**Amended by**: [ADR-0138](0138-the-terminal-keeps-drawing-from-events.md) · [ADR-0150](0150-the-mac-app-is-a-tauri-app.md)

## Context

The plan was one Tauri app for every system, driving a `servo` process. The owner works on a Mac, expects most
users to, and wants widgets, Shortcuts, Spotlight, notifications that can be acted on, and a menu bar item. Tauri
reaches those only through Swift code beside it.

An app that is not written in Rust cannot use Servo's crates. The session connection covers one running session.
Finding, starting, and trusting one is Rust code in the command line, and the rules that fold a session's events
into what a person reads are in the terminal's crate.

## Decision

1. **The Mac app is native**, in Swift, in this repository. It comes first.
2. **Linux and Windows get an app around the web interface**, after that interface exists. Windows also waits for Servo
   itself to run there (`F41`).
3. **Every app reaches Servo through `servo rpc`**, one process that speaks JSON-RPC on its input and output. None links
   a crate of Servo's, opens its sockets, or reads its files.
4. **The session's host turns events into blocks**, and every surface draws those, the terminal included once it is a
   client. This is the case for which [ADR-0050](0050-accepted-review-risks.md) kept `ARCH-30` open.
5. **What ships for macOS is signed and notarized** with the owner's Developer ID, the `servo` binary included. The
   certificate is in a protected environment of the release workflow that opens only for a release tag after the owner
   approves the run. This changes ADR-0081, whose workflow held no secret and whose binaries had no Apple signature.

## Alternatives Considered

- **One Tauri app for all three systems.** One interface to build. The Mac integrations would be a second, Swift program
  inside it, and the window would never quite feel like a Mac app.
- **Linking Servo as a library** into the app. It needs exported C functions, which the ban on `unsafe` code rules out,
  and it would put a session inside the app, against [ADR-0062](0062-a-session-has-its-own-host.md).
- **Each app folding events by itself.** No new protocol. Three more versions of rules that change with most features.
- **Signing on the owner's Mac.** The certificate would never leave it, but the published files would not be the ones CI
  built and attested.

## Consequences

- **Two interfaces to build and keep in step**, one native and one for the web. The owner accepts that cost. Shared blocks
  and `servo rpc` keep what they do the same, and only how it looks is built twice.
- **A second language in the repository**, with its own checks. They run only when the app or the protocol changes.
- **No Mac App Store.** Its sandbox also covers a `servo` inside the app, which could then not run the owner's tools in the
  owner's folders. The owner chose to leave the store out.
- **A stolen GitHub account could ask for a signed build**, but not approve one without the owner's second factor.
- **The terminal has to change** to draw from blocks, which `F136` already requires in part.

## Revisit When

- Apple lets a store app run developer tools outside its container.
- The web interface turns out good enough on a Mac that the native app is not worth its second set of screens.
- Someone else wants to build on `servo rpc`, which then needs a promise of stability.

## Related

[ADR-0005](0005-process-per-session.md) · [ADR-0050](0050-accepted-review-risks.md) · [ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0081](0081-release-binaries-built-in-ci.md)
