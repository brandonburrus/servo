---
type: Architecture Decision Record
title: "ADR-0160: An access password comes on top of the link"
description: The owner can set a password for the web interface. It is asked for after the one-time link and after a long pause, and never lets a browser in by itself.
tags: [spec, adr, web, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0160: An access password comes on top of the link

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0084](0084-the-web-interface-signs-in-with-a-key.md)
**Amended by**: [ADR-0176](0176-a-passkey-comes-on-top-of-the-browsers-key.md)

## Context

ADR-0084 lets a browser in with a one-time link and knows it by a key from then on. The owner wants people to be able to
set an access password as well. Whoever gets in can run commands on the machine, so a password that a person sets to be
safer must not make Servo easier to enter.

## Decision

1. **A password is a second step.** A new browser needs a link and then the password. A signed-in browser that was away
   for 12 hours needs its key and then the password.
2. **It is optional**, off at first, and set or removed only in the owner's terminal.
3. **Five wrong passwords forget the browser.** Only a new link starts over.
4. **ADR-0084 stands otherwise.** There is still no cookie and no token.

## Alternatives Considered

- **A password in place of the link.** A new device could sign in with nothing but what the owner remembers. Everyone who
  can open the address could guess at it, and whoever learned it would have the machine until it was changed. Setting a
  password would then make Servo less safe than having none.
- **Both, as the owner chooses.** Two ways to set one thing up, one of them the weaker, and a name that does not say which.
- **Waiting for passkeys** (`F162`). They do the same job better, but each address needs one, and they are more to build.

## Consequences

- An unlocked phone in someone else's hand, or a copied key, is worth little after 12 hours. Before that it still is.
- Strangers cannot guess, and cannot lock the owner out by guessing.
- A forgotten password costs nothing but setting another one at the computer.

## Related

[ADR-0084](0084-the-web-interface-signs-in-with-a-key.md)
