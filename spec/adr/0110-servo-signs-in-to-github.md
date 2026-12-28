---
type: Architecture Decision Record
title: "ADR-0110: Servo can sign in to GitHub itself, and only to read"
description: An optional sign-in through a read-only GitHub App and the device flow, kept in the keychain and used by the github plugin before gh's login.
tags: [spec, adr, plugins, security, desktop]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0110: Servo can sign in to GitHub itself, and only to read

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md)
**Amends**: [ADR-0099](0099-github-references-resolve-through-gh.md)
**Amended by**: [ADR-0122](0122-servo-pushes-and-merges-for-the-owner.md) · [ADR-0140](0140-servos-sign-in-can-write.md)

## Context

The [Mac app](../tech/mac-app.md#pull-requests) shows the pull request of each session's branch. [ADR-0099](0099-github-references-resolve-through-gh.md)
reads GitHub only through `gh`, and stores no token. The owner pointed out that somebody who installs an app may not have `gh`, and asked for
an optional step on the first start that signs in to GitHub. It is optional because not everybody uses GitHub.

GitHub offers two kinds of app and two ways to sign in. An OAuth app has no read-only access to private repositories: its `repo` scope also
writes. A GitHub App has separate read permissions, and has to be installed for a private repository. The browser flow needs a client
secret, also with PKCE. The device flow needs none.

## Decision

1. **Signing in is optional**, and Servo is complete without it. `gh`'s login still works, for whoever has it and for hosts other than
   `github.com`.
2. **Servo is a GitHub App that can read** metadata, pull requests, and issues, and nothing else. The owner chose this over an OAuth app.
3. **It signs in with the device flow.** Servo's source is public, and a secret in it would be none.
4. **The tokens are in the keychain, and only the `github` plugin on the host uses them.** They reach no command, model, log, or file.
5. **The sign-in comes before `gh`** for `github.com`, for everything that the plugin reads.

The rest of ADR-0099 stands: the plugin can be removed, a project has to be trusted, and what GitHub answers is data.

## Alternatives Considered

- **`gh` only.** No token to protect. It is what the owner turned down, since the app would need a tool that many do not have.
- **An OAuth app.** One click covers every repository. But a token that can write to all of them would lie on the machine to show an icon.
- **The browser flow with PKCE.** No code to enter, and GitHub prefers it because someone can be tricked into entering a stranger's code. It needs a client
  secret in a public program, and a browser on the same machine. What a stolen sign-in could do here is read.
- **A token that the owner makes and pastes.** Nothing to register, and many steps for the owner.
- **A server of Servo's own that keeps the secret.** Servo has none, and an app that sends nothing elsewhere would now depend on one.

## Consequences

- The pull requests of a private repository take one more step on GitHub, and in an organization perhaps its owner's agreement.
- Somebody has to own the app's registration at GitHub. More permissions later have to be agreed to by everyone who installed it.
- Servo has a credential of its own for GitHub to keep, refresh, and redact.
- Anyone can use the public client ID to start a sign-in that carries Servo's name. The permissions keep that to reading.

## Revisit When

- Servo should write to GitHub, such as opening or merging a pull request.
- The terminal should offer signing in too.

## Related

[GitHub references](../tech/github.md#signing-in) · [Mac app](../tech/mac-app.md#github) · [ADR-0099](0099-github-references-resolve-through-gh.md)
