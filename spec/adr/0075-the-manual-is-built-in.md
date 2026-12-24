---
type: Architecture Decision Record
title: "ADR-0075: The manual is built into the binary from the site's own pages"
description: The CLI embeds the current docs pages through a link into the docs tree, and it and the site each turn MDX into Markdown, held together by one shared case.
tags: [spec, adr, cli, docs]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0075: The manual is built into the binary from the site's own pages

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus

## Context

The model needs Servo's manual to answer questions about Servo, offline and for
the version that is running. The pages are MDX under `docs/content/latest/`, which
is outside the CLI crate, and a published crate carries only its own directory.

## Decision

`cli/docs` is a symbolic link to `../docs/content/latest`. `build.rs` embeds every
page, and `cargo package` follows the link, so a published crate holds the pages of
its own version with nothing generated or copied by hand.

MDX becomes Markdown twice: in Rust for `servo docs`, and in TypeScript for the
site's `.md` pages and `llms.txt`. One case in `testing/docs-markdown/` holds the
two to the same output, and each side fails its tests when any current page keeps a
component tag.

## Alternatives Considered

- **A committed converted copy under `cli/`.** Rejected: every docs change doubles
  in the diff, can drift, and conflicts on merge.
- **A snapshot taken at release, like the changelog.** Rejected: a build between
  releases would describe the last one, and a release gains a step to forget.
- **Fetch from the site.** Rejected: it needs a network and another version answers.
- **One converter in JavaScript, run by the Rust build.** Rejected: building the
  crate would need Node.

## Consequences

- The binary grows by the size of the pages, about 1 MB.
- A new MDX component needs both converters.
- A docs change is also a `servo-agent` change: `task verify:changed` treats it so.
- The checkout needs symbolic links.

## Related

[Tech spec: Documentation site](../tech/docs-site.md) ·
[Tech spec: Surfaces](../tech/surfaces.md)
