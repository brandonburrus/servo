---
type: Architecture Decision Record
title: "ADR-0166: An app changes a pull request when the owner presses a button for it"
description: Beside auto-merge, Servo's sign-in may write what the owner asks for at an app. It covers reviewers, labels, the text, the end of a draft, and running a check again.
tags: [spec, adr, security, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0166: An app changes a pull request when the owner presses a button for it

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0144](0144-servos-sign-in-can-write.md)
**Amended by**: [ADR-0188](0188-the-app-closes-and-reopens-pull-requests.md)

## Context

[ADR-0144](0144-servos-sign-in-can-write.md) lets Servo's sign-in write, and says that only auto-merge does. The [pull requests view](../tech/mac-app.md#the-pull-requests-view)
therefore only read, and the owner had to go to GitHub to ask for a review, add a label, or correct the text. The owner wants to do that in the app, and to create the pull request with one click.

## Decision

1. **Calls of `servo rpc` may write what the owner pressed**: the text, labels, and reviewers of a pull request, the end of a draft, and running a job of GitHub Actions again.
2. **Each request is fixed by Servo**, for a trusted project and the repository of its remote. The app gives a number, a name, or a text, and no address.
3. **Creating goes through the model**, in a turn of the session with its own permissions, as with `/auto-merge`. It needs no auto-merge.
4. **A text is saved only over the one that the owner saw.** One that changed, was cut, or has something hidden is refused.
5. **The rest of ADR-0144 stands.** Merging stays with auto-merge, and the model can use none of these calls.

## Alternatives Considered

- **Have the model make each change.** It takes a turn and costs money for what a click can do.
- **Links to GitHub only.** The owner leaves the app for each small change.

## Consequences

- No new permission at GitHub is needed. Teams can't be asked for a review, since listing them needs one.
- Any client of `servo rpc` can make these changes. It runs as the owner, and can already have a session do them.

## Related

[Calls about workspaces](../tech/rpc.md#about-workspaces) · [Auto-merge for an app](../tech/auto-merge.md#for-an-app)
