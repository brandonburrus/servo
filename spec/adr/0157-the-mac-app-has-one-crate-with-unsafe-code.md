---
type: Architecture Decision Record
title: "ADR-0157: The Mac app has one crate with unsafe code"
description: Chromium needs an application object of a class of its own, which Rust can define only with unsafe code. A small unpublished crate under app/ holds that and nothing else.
tags: [spec, adr, desktop, browser, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0157: The Mac app has one crate with unsafe code

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amended by**: [ADR-0178](0178-the-crate-with-unsafe-code-holds-what-macos-calls.md)
**Amends**: [ADR-0112](0112-the-browser-is-a-part-of-the-mac-app.md)

## Context

Servo forbids `unsafe` code in every crate. Chromium on macOS wants the app's `NSApplication` to be of a class that says
whether it is handling an event right now, and stops the app at the first click otherwise. A class for macOS can only be
defined in Rust with `unsafe`. No package has this class without replacing Tauri's web view as well.

## Decision

1. **`app/shell/object` holds that class and nothing else.** It is about 50 lines, is never published, and denies an
   `unsafe` block without a reason beside it.
2. **All other code goes on without `unsafe`**, the rest of the browser included.
3. **ADR-0112 stands otherwise.** The app has the browser and its logic. The proxy is in `servo rpc`, and the `canvas`
   plugin passes the command on.

## Alternatives Considered

- **`tauri-runtime-cef`**, which has the class. It is an early version for Tauri 3, and draws the whole app with Chromium.
- **The class in Swift or Objective-C.** It needs a second compiler in the build, and the call into it is `unsafe` as well.
- **Allowing `unsafe` in the shell.** The compiler would then no longer refuse it in the other files.

## Consequences

- A change to that crate needs a closer look than others.
- The rule in `AGENTS.md` names the exception.

## Revisit When

- The `cef` crate, or Tauri, offers the class.

## Related

[Browser canvas](../tech/browser.md) · [ADR-0150](0150-the-mac-app-is-a-tauri-app.md)
