---
type: Architecture Decision Record
title: "ADR-0188: The app closes and reopens a pull request for the owner"
description: What the owner may press at an app also covers the state of a pull request, which becomes a draft, open, or closed. Merging stays with auto-merge.
tags: [spec, adr, security, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0188: The app closes and reopens a pull request for the owner

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0166](0166-the-app-changes-pull-requests-for-the-owner.md)

## Context

[ADR-0166](0166-the-app-changes-pull-requests-for-the-owner.md) names what an app may write at GitHub when the owner presses a button. Of the state of a pull request that is only the end of a draft. The owner wants to
change the state where it is shown, between draft, open, and closed.

## Decision

1. **`pulls.change` takes a `state`**: `draft`, `open`, or `closed`. Servo reads what the pull request is, and sends only the requests that it takes to get there.
2. **Closing asks nothing first**, since the same menu opens it again.
3. **A merged one is refused**, and nothing here merges. The rest of ADR-0166 stands.

## Alternatives Considered

- **A question before closing.** It can be taken back with one click, so the question would only be in the way.
- **A call for each change.** An app would have to know which ones lead from a closed draft to an open pull request.

## Consequences

- GitHub tells those who follow the pull request when it is closed or opened again.
- A closed one that becomes a draft is open for a moment, and one whose branch is gone can't be opened. The app shows GitHub's reason.

## Related

[Calls about workspaces](../tech/rpc.md#about-workspaces) · [The pull requests view](../tech/mac-app.md#the-pull-requests-view) · `S1161`
