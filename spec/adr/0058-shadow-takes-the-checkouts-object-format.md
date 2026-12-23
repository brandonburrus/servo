---
type: Architecture Decision Record
title: "ADR-0058: The checkpoint shadow takes the checkout's object format"
description: A new shadow repository is made with the checkout's SHA-1 or SHA-256 object format, read from the one config key that names it, so that it can borrow the checkout's objects.
tags: [spec, adr, plugins, sessions]
status: stable
generated: { by: "claude-code/claude-sonnet-5-6", at: "2026-12-22T00:00:00Z" }
---

# ADR-0058: The checkpoint shadow takes the checkout's object format

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0034](0034-checkpoints-plugin.md)

## Context

[ADR-0034](0034-checkpoints-plugin.md) has the shadow repository borrow the
checkout's objects through `objects/info/alternates`, and says the checkout's
config is never read. The shadow was made with Git's default format, SHA-1. Git
cannot share objects between SHA-1 and SHA-256 repositories, so over a SHA-256
checkout nothing was borrowed and every session stored a full copy of the
checkout. The default could also be changed by `GIT_DEFAULT_HASH` in the
person's environment.

A repository names its object format in one place, the
`extensions.objectFormat` key of the config file its worktrees share.

## Decision

A new shadow takes the checkout's object format. To learn it, the plugin runs
`git config --no-includes --file <common>/config --get extensions.objectFormat`
from `/`. `sha256` means SHA-256. Anything else, a missing key, or a query that
fails, means SHA-1.

This replaces ADR-0034's statement that the checkout's config is never read with
a narrower one: that key is the only thing read from it, once, when the shadow is
made. Git does not take the checkout as its repository for the query, and follows
no include, so nothing in the file is applied or run. The checkout's own git is
still never run and its hooks are never read.

`git init` is given the format in `GIT_DEFAULT_HASH`, for SHA-1 as well, so the
environment does not choose. A Git older than 2.29 ignores the variable and makes
SHA-1, where `--object-format` would be refused.

An existing shadow is neither converted nor deleted. One whose format differs
from the checkout's keeps listing and restoring its rows from its own copies.

## Alternatives Considered

### Infer the format from the object store

- **Pros:** The config stays unread.
- **Cons:** The format would be guessed from the length of loose object names or
  the layout of pack indexes. A new repository has neither.
- **Why rejected:** The key is where Git itself looks.

### Ask Git for the checkout's format

`git rev-parse --show-object-format` in the checkout.

- **Pros:** Git's own answer.
- **Cons:** It runs Git with the checkout as its repository, under the config the
  checkout controls.
- **Why rejected:** ADR-0034 keeps the checkout's config from deciding what runs.

### Replace a shadow of the wrong format

- **Pros:** An affected session stops copying the checkout.
- **Cons:** Its restore points would be lost, or every commit and tree rewritten.
- **Why rejected:** Disk use is not worth a session's undo history.

## Consequences

- New sessions over a SHA-256 checkout store only new or changed content.
- A session whose shadow was made before this keeps storing full copies.

## Related

[ADR-0034](0034-checkpoints-plugin.md) · [Tech spec: Plugin system](../tech/plugin-system.md#checkpoints-plugin)
