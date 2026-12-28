---
type: Architecture Decision Record
title: "ADR-0141: A sandboxed command can show a notification"
description: The macOS sandbox opens the one service that shows a notification, so that osascript works in it, and keeps those that steer other apps closed.
tags: [spec, adr, sandbox, macos]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0141: A sandboxed command can show a notification

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0015](0015-macos-containment-policy-and-egress.md)

## Context

An [automation](../tech/automations.md) was asked to notify its owner, and `osascript -e 'display notification ...'` failed in the sandbox. Servo's own notifications say that a run finished,
stopped, or has a question, in fixed words. They cannot say what a run found.

## Decision

**The `macos` executor also allows `com.apple.usernoted.daemon_client`**, the service that takes a notification. Nothing else is opened, for no program in particular: a rule for `osascript` alone would hold back
nothing, since every command can run it.

The services with which a program finds and steers other apps stay closed, as do the pasteboard and the keychain.

## Alternatives Considered

- **A command of Servo's that shows the text from outside the sandbox.** It opens no service and would work on Linux too. Scripts and models already know `osascript`, and would go on failing with it.
- **Only point to `tell: always`.** It says that a run finished and not what it found.
- **Open every service that `osascript` asks for.** It asks for about twenty, among them those for the pasteboard, for starting apps, and for steering them. A notification is shown without them.

## Consequences

- A notification of a command looks like one of Servo's own, because macOS shows both under Script Editor. Its text can come from the model, or from something that it read, and can show on a locked screen.
- The promises of the [security position](../SECURITY.md#what-servo-promises) hold: no file, secret, or host is in reach that was not before.
- The service has no public contract, so a release of macOS can rename it. Notifications then stop, and nothing opens.
