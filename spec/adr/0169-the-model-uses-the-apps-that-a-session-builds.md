---
type: Architecture Decision Record
title: "ADR-0169: The model uses the apps that a session builds"
description: A computer command lets the model use a Mac or Simulator app that it built, contained where possible, through a helper of the Mac app that holds the macOS permissions.
tags: [spec, adr, desktop, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0169: The model uses the apps that a session builds

**Status**: Proposed
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Builds on**: [ADR-0086](0086-a-browser-the-model-drives-asks-for-each-site.md) · [ADR-0112](0112-the-browser-is-a-part-of-the-mac-app.md) · [ADR-0015](0015-macos-containment-policy-and-egress.md)

## Context

The model can see the web pages that it builds and not the apps. Using an app needs macOS permissions that cover every program of the Mac, and an app that the model built is
a program outside the sandbox once it is started in the ordinary way. The owner chose testing what a session builds as the first use.

## Decision

1. **A `computer` command**, reached through `bash`, reads a window as text first and as a picture second, and clicks by name first and by place second.
2. **Only apps that the session built and opened**, below its project or in the iOS Simulator. Every other app is refused.
3. **The app runs contained where it can.** Outside the sandbox it runs only after the owner's answer, for one build.
4. **It is a part of the Mac app**, and a helper with its own identity holds the macOS permissions, so that no command of a session gets them.
5. **It stays in the background.** It never takes the screen, the pointer, or the keyboard from the owner.
6. **Only the owner turns it on**, with `/computer-use`, in each session. The model does not know of it before.
7. **`Esc` twice stops it at once**, whichever app is in front. While Servo cannot hear that, no step runs.
8. **Pictures are small** unless the model asks for the full resolution.

What drives the apps, and whether macOS 27.3 can limit it to chosen apps, is open until a prototype has shown [what works](../tech/computer-use.md#what-a-prototype-has-to-show).

## Alternatives Considered

- **The vendors' own computer use tools.** Models are trained on them, so clicks by place may be more exact, and Claude's looks for misleading text on the screen. They differ in actions and in how
  places are counted, Claude's adds about 4,500 tokens to each request, and a second tool breaks the rule of one.
- **Any app from the start, with a question for each.** More useful, and it acts with the owner's rights in many more places before any of it is proven.
- **A virtual Mac.** Nothing of the owner's is in reach. It takes tens of gigabytes and a setup of its own.
- **In the terminal too.** The permission would belong to the terminal, and to everything that runs in it.
- **An MCP server of somebody else's.** It works today, without pictures, since Servo leaves them out of MCP results, and it is held by no question for each app.

## Consequences

- The model can check its own work on an app, and the owner can go on working meanwhile.
- `spec/SECURITY.md` gets one more question and one more exception, when this is built.
- The sandbox gets a second set of limits, for a program that shows windows.
- What works only in front of the screen cannot be tested.

## Related

- [Computer use](../tech/computer-use.md), [Browser canvas](../tech/browser.md), `F225`
