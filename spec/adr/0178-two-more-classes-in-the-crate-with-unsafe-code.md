---
type: Architecture Decision Record
title: "ADR-0178: Two more classes in the crate with unsafe code"
description: The Finder's items, selected text, and a file that is dragged out each need an object of a class of the app's own. These two join the application object in the one crate that may have unsafe code, and any more need the owner's approval.
tags: [spec, adr, desktop, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# ADR-0178: Two more classes in the crate with unsafe code

**Status**: Accepted
**Date**: 2026-12-31
**Deciders**: @brandonburrus
**Amends**: [ADR-0157](0157-the-mac-app-has-one-crate-with-unsafe-code.md)

## Context

[ADR-0157](0157-the-mac-app-has-one-crate-with-unsafe-code.md) gives `app/shell/object` the application object that Chromium
needs, and nothing else. macOS hands over a folder or selected text by calling a method of an object of the app, and asks another
one what may become of a file that is dragged out. Rust can define such classes only with `unsafe`, and Tauri has neither.

## Decision

1. **`app/shell/object` holds two more classes**: one for services, and one for a drag. macOS offers no other way to them.
   The owner allowed these two and no kind of code in general. **Any further `unsafe` code needs the owner's approval first**,
   in this crate too, and a decision record.
2. **It decides nothing.** What came is read and checked in the shell, which stays without `unsafe`, as does all other code.
3. **ADR-0157 stands otherwise**: one crate, never published, with a reason beside each `unsafe` block.

## Alternatives Considered

- **`tauri-plugin-drag`** for the drag. It is one more dependency with `unsafe` code of its own, and does nothing for services.
- **A Finder extension in Swift.** It needs an app that is signed by its team, and a second compiler in the build.
- **Leaving both out.** Nothing else puts Servo into the menus of other apps before the app is signed.

## Consequences

- The crate grows from about 75 lines to about 350. A change to it still needs a closer look than others.

## Related

[Mac app](../tech/mac-app.md#from-other-apps) · [ADR-0150](0150-the-mac-app-is-a-tauri-app.md)
