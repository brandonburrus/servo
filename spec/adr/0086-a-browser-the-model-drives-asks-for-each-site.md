---
type: Architecture Decision Record
title: "ADR-0086: A browser the model drives asks for each site"
description: The browser canvas is embedded Chromium outside the sandbox. Its boundary is the site, held by the plugin and by a proxy, and passwords, files, and scripts stay with the owner.
tags: [spec, adr, desktop, browser, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0086: A browser the model drives asks for each site

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amended by**: [ADR-0112](0112-the-browser-is-a-part-of-the-mac-app.md)
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0054](0054-command-permissions.md) · [ADR-0015](0015-macos-containment-policy-and-egress.md)

## Context

The model should see and use the pages that it builds, and sometimes others. A browser runs outside the sandbox, so it is a
way around `sandbox.network`: an address alone can carry code out, and text on a page can steer the model. It can also hold
the owner's sign-ins.

Firefox cannot be embedded in a Mac app today. Apple's web view gives a program little of what developer tools give. CEF is
Chromium made for embedding, about 106 MB, and follows Chrome's fixes by days.

## Decision

1. **Chromium (CEF), as a real view in the Mac app**, downloaded by the app and signed by the owner's team. If its sandbox
   does not work from there, it goes into the app.
2. **A session's own servers open freely. Every other site is asked about**, in every permission mode, for once, the
   session, or the project. A session's own server is a port that it [was allowed to listen
   on](0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md).
3. **On an allowed site the model reads, clicks, and types.** Password fields, files, and its own scripts stay with the
   owner, who can take over at any time.
4. **The rules are held twice**: by the plugin before each step, and by a proxy of Servo's that all of Chromium's traffic
   goes through.
5. **A page of the session's own server loads only from sites that were allowed for that**, since the model could have
   written it. A yes to open a site is not a yes to load from it.
6. **The logic is in a plugin** that speaks Chromium's developer protocol through the app. The model never sends it.
7. **Only a call that the model itself wrote can drive it.** What runs inside the sandbox, a package's script for one,
   can make no other, since every command there can reach Servo's own commands.

## Alternatives Considered

- **Following the permission mode.** Nothing new to learn. In `all`, any site would open.
- **Any site.** The best for research, and no boundary at all.
- **Asking before everything that sends.** Safest where the owner is signed in. A page does not say which button matters,
  so it would ask all the time.
- **Chromium's own hooks in place of a proxy.** They do not see every socket and worker.
- **The owner's own browser.** All sign-ins would be there, for the model as well.
- **A separate program that is drawn into the panel.** A crash could not reach the app, and an update needs no restart.
  Typing, drag, and VoiceOver would have to be built again.

## Consequences

- The model sees what it built, and the owner watches it happen.
- On a site where the owner is signed in, one click can do harm. The question about the site is the only place where that
  is decided.
- Servo publishes a signed Chromium and has to be quick about it. The app says how old its own is.
- A crash of Chromium can take the app down. Sessions run in their hosts and go on.
- It needs the Mac app to run. The web interface shows only what was done.
- Commands can give the model pictures, which other plugins can use as well.

## Revisit When

- The prototype shows that Chromium cannot be kept beside the app, or behaves badly in it.
- CEF supports being shared or updated by itself on macOS.
- Owners answer the question about a site without reading it.

## Related

[ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0054](0054-command-permissions.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0087](0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md)
