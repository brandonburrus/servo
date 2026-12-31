---
type: Architecture Decision Record
title: "ADR-0176: A passkey comes on top of the browser's key"
description: A browser that is signed in to the web interface can have a passkey, which it is asked for after 12 hours away. It never lets a browser in by itself.
tags: [spec, adr, web, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# ADR-0176: A passkey comes on top of the browser's key

**Status**: Accepted
**Date**: 2026-12-31
**Deciders**: @brandonburrus
**Amends**: [ADR-0084](0084-the-web-interface-signs-in-with-a-key.md) · [ADR-0160](0160-an-access-password-comes-on-top-of-the-link.md)

## Context

ADR-0084 knows a browser by a key that any page of its address can use, so an unlocked phone in someone else's hand opens
every session. ADR-0160 lets the owner set a password against that, which few people do. Passkeys do the same with a
finger. They belong to a name and not to a port, and every dev server on the machine shares the name `localhost`.

## Decision

1. **A passkey is a second step**, after the browser's own key, when the browser was away for 12 hours. A page that stays
   connected is not asked.
2. **It is offered once to every browser** whose device can check its owner, also to those that are signed in already.
   The owner can say no.
3. **Each browser has its own**, and Servo accepts no other one for it.
4. **The password stands in for it.** Without a password, a code from the terminal does, and takes the passkey away.
5. **ES256 only, with the owner recognized, and no attestation.** The library that Servo already has can check it.

## Alternatives Considered

- **A passkey in place of the key.** The owner would be asked at every reconnection, and a phone reconnects each time its
  screen turns off. A dev server on another port could also ask for the same passkey, and only the key belongs to a port.
- **A passkey in place of the one-time link.** A synced passkey would let in any device of the owner's account with one
  touch, and so would whoever gets into that account.
- **Asking after an hour.** Safer on a phone, and the owner found 12 hours to be the better trade.
- **A library for WebAuthn.** It would bring many crates for one kind of signature that `ring` checks already.

## Consequences

- An unlocked phone in someone else's hand, or a copied key, opens nothing once nobody used that browser for 12 hours.
  Until then it does, and whoever goes on using it is not asked.
- Nothing about the first sign-in changes, so a passkey can only make a browser harder to use for someone else.
- `localhost` and the Tailscale name each need a passkey of their own, because each is a browser of its own to Servo.

## Related

[ADR-0084](0084-the-web-interface-signs-in-with-a-key.md) ·
[ADR-0160](0160-an-access-password-comes-on-top-of-the-link.md)
