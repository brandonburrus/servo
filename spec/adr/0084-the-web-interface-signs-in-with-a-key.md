---
type: Architecture Decision Record
title: "ADR-0084: The web interface signs in with a key, not a cookie"
description: servo web listens on loopback only, is reached from elsewhere through Tailscale or SSH, and knows a browser by a signature instead of a cookie, a token, or a proxy's word.
tags: [spec, adr, web, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0084: The web interface signs in with a key, not a cookie

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amended by**: [ADR-0160](0160-an-access-password-comes-on-top-of-the-link.md) · [ADR-0176](0176-a-passkey-comes-on-top-of-the-browsers-key.md)
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0062](0062-a-session-has-its-own-host.md)

## Context

Whoever can use the web interface can run commands on the owner's machine. Several tools of this kind were taken over
through a page on `localhost`: [opencode](https://github.com/anomalyco/opencode/security/advisories/GHSA-vxw4-wv6m-9hhh)
had no sign-in, [Vite](https://github.com/vitejs/vite/security/advisories/GHSA-vg6x-rcgg-rjx6) did not check who opened its
WebSocket, and OpenClaw trusted whatever came from the machine itself.

Servo has a case of its own: it starts dev servers. Cookies [are not kept apart by
port](https://www.rfc-editor.org/rfc/rfc6265#section-8.5), so a page on `localhost:3000` is sent the cookie of
`localhost:5470`. `SameSite`, `Secure`, and `__Host-` do not change that. The prompts that Chrome and Firefox now show
before a site reaches the local machine do not cover one local port reaching another, and no release of Safari was found
that has them.

The owner wants to use it from a phone and other computers as well.

## Decision

1. **Servo listens on loopback only.** Other devices come through Tailscale's `serve` or an SSH tunnel.
2. **A browser is let in once**, with a code that works one time and for 5 minutes, and is in the part of a link that is
   never sent to a server.
3. **From then on it is known by a key pair** that it made. The browser stores the private half so that no script can
   read it, and Servo takes it from the one address it signed in at. Each connection signs a fresh challenge.
4. **Everything but the page's own files goes over that connection.** No other request does or shows anything.
5. **Nothing else counts as proof**: not coming from this machine, and not the name that Tailscale adds.
6. **Passkeys come later** (`F162`) and are then meant to become the default.

## Alternatives Considered

- **A password.** Works without a terminal. It can be guessed and typed into a false page, and it still needs a cookie or
  a stored token afterwards.
- **A token in the link**, then a cookie, as Jupyter and VS Code do. Simple and well known. The cookie reaches other
  ports, and Jupyter's token has [leaked into logs](https://osv.dev/vulnerability/GHSA-c3mw-737p-c7g2).
- **Passkeys from the start.** The strongest. Each address needs its own, the first one needs a code anyway, and it is
  more to build. The owner put it second.
- **Tailscale's identity headers.** No sign-in at all. Tailscale itself says that other programs on the machine can forge
  them, and here a model runs those programs.
- **A name such as `servo.localhost`** to keep the cookie apart. A program on another port can still answer for that name.
- **A relay** that both sides call, as Claude Code and Codex use. It reaches everywhere and needs a service that somebody
  runs and that sees who connects.

## Consequences

- There is nothing to steal from a log or a cookie, and forging a request from another site does nothing.
- A program that can read the browser's own files can copy the key. Chromium was tried and stores it unencrypted. The
  sandbox therefore has to deny commands the browsers' folders.
- Whoever serves a page at the same port while Servo does not can keep it in the browser and use the key later. The
  sandbox keeps commands off the port, and launchd or systemd holds it for a service. Another account on the same
  computer remains, and a port that changes with each run is the answer there.
- Pictures and downloads cannot have an ordinary address. They come over the connection.
- A browser that clears its storage has to be let in again. Safari does so after 7 days of use without a click
  on the page, unless it is on the home screen.
- An unlocked phone in someone else's hand is the owner, until passkeys arrive.
- The owner needs Tailscale or SSH to use a phone.

## Revisit When

- Passkeys are built, and become the default.
- Browsers keep cookies apart by port.
- People without Tailscale ask for a phone, which would bring the relay back.

## Related

[ADR-0062](0062-a-session-has-its-own-host.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md)
