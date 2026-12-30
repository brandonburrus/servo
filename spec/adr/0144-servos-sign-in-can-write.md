---
type: Architecture Decision Record
title: "ADR-0144: Servo's sign-in to GitHub can write, so that auto-merge needs no gh"
description: Servo's GitHub App may change pull requests, code, and workflow files in the repositories the owner chose for it. Only auto-merge uses that.
tags: [spec, adr, security, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0144: Servo's sign-in to GitHub can write, so that auto-merge needs no gh

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0110](0110-servo-signs-in-to-github.md) · [ADR-0122](0122-servo-pushes-and-merges-for-the-owner.md)
**Amended by**: [ADR-0147](0147-the-model-looks-after-its-pull-request.md) · [ADR-0166](0166-the-app-changes-pull-requests-for-the-owner.md)

## Context

[ADR-0110](0110-servo-signs-in-to-github.md) lets Servo sign in without `gh`, and only to read. [ADR-0122](0122-servo-pushes-and-merges-for-the-owner.md) then
left everything that [auto-merge](../tech/auto-merge.md) writes to `gh` and the owner's Git login. Whoever signs in with Servo has no `gh`, so for them auto-merge
could not open, answer, or merge. The owner wants it to. An app's permissions are best chosen before anyone installs it, since everyone who has it must agree to more.

## Decision

1. **Servo's GitHub App may write pull requests, contents, and workflow files.** It reads metadata, issues, checks, commit statuses, and Actions.
2. **Only auto-merge writes with it**, with the requests of ADR-0122: fixed by Servo, and for the repository and number that the owner turned it on for. The model still changes
   files and commits, and nothing else.
3. **The sign-in is used where it reaches, and `gh` elsewhere.** It can write only to repositories that the owner chose for Servo's app and can write to themselves.
4. **Pushing uses it too.** Git gets the token for that one push and address, in no argument, file, or remote.
5. **The rest of ADR-0110 stands**: the device flow, the keychain, the two hosts, and that no command, hook, MCP server, or agent gets a token.

## Risks taken

- **A stolen sign-in can change code**, in the chosen repositories. An access token ends after 8 hours. The one that renews it works once and ends
  after 6 months without use. Both lie in the keychain, which the sandbox closes to the model's commands. With the sandbox off, the model could reach them, as it could `gh`'s.
- **Somebody can be tricked into entering a stranger's code.** Servo's client ID is public, so anyone can start a sign-in in its name, and whoever talks the owner into
  entering that code gets a token like the owner's. Under ADR-0110 it could only read. Servo can't prevent this. It says beside its code to enter only one that it shows, and a token
  reaches no more than the chosen repositories. `gh` has the same weakness with a login that reaches all of them.

## Alternatives Considered

- **Stay with reading.** The safest. Auto-merge then stays closed to everyone without `gh`.
- **A second app that can write.** Reading would stay harmless. The owner would sign in, and choose repositories, twice.
- **Leave out workflow files.** GitHub then refuses every push and update with a change to one, also when it comes from the base branch.

## Related

[Signing in](../tech/github.md#signing-in) · [Auto-merge](../tech/auto-merge.md#logins)
