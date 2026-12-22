---
type: Architecture Decision Record
title: "ADR-0042: The workspace manifests define the published crate set"
description: Treat each workspace crate's publish flag as the sole definition of the published set, derive its dependency order from cargo metadata, fail on invalid sets, and package every published crate before the first upload.
tags: [spec, adr, release, build]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-20T00:00:00Z" }
---

# ADR-0042: The workspace manifests define the published crate set

**Status**: Accepted
**Date**: 2026-12-20
**Deciders**: @brandonburrus
**Amends**: [ADR-0010](0010-publishable-crates.md) · [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0020](0020-publish-the-context-and-compaction-plugins.md) · [ADR-0022](0022-publish-the-context-files-plugin.md) · [ADR-0024](0024-publish-the-skills-plugin.md) · [ADR-0026](0026-publish-the-mcp-plugin.md) · [ADR-0028](0028-worktree-plugin.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md) · [ADR-0032](0032-btw-plugin-and-ephemeral-forks.md) · [ADR-0034](0034-checkpoints-plugin.md)

## Context

Before this decision, the release tooling carried a hand-maintained list of
published crates. Each crate added to the published set edited that list in
`scripts/publish-crates.sh`, the release skill, the specs, and the docs, and
added a paragraph with an ordinal and a crate count to a new ADR. The list could
drift from the workspace manifests, and nothing compared the two. A packaging
failure could also be discovered only after earlier crates had already been
uploaded to crates.io, where a bad upload cannot be undone.

Cargo already records the answer. A workspace member with `publish = []` is
unpublished; a member with an omitted `publish` or a crates.io registry list is
published, and its path dependencies define the order in which versions must be
uploaded.

## Decision

The workspace manifests are the sole source of the published set and its order.

- **Published predicate.** A workspace crate is published when its manifest
  leaves `publish` unset or names crates.io; it is unpublished when `publish =
  []`. A manifest naming only another registry is invalid for this workspace and
  fails planning.
- **Planner.** `scripts/publish-plan.py` reads `cargo metadata --locked --no-deps
  --format-version 1` and prints the published crates in a deterministic
  dependency order. It fails when a workspace member is missing from the
  metadata, a package name is duplicated, a published crate path-depends on an
  unpublished or outside-workspace crate, the path-dependency graph has a cycle,
  or no crate is published.
- **Release script.** `scripts/publish-crates.sh` asks the planner for the
  ordered published set and the unpublished exclusions. It runs `cargo package
  --workspace --locked` with every unpublished crate excluded before reading the
  index or uploading anything, so a crate that cannot be packaged fails the
  release locally while every upload is still reversible. `--list` prints the
  ordered set; `--preflight` runs only the package verification.
- **No CI check.** Releases are published from a local checkout, so CI does not
  package the crates; the release script's own package run is the check.
- **Prose.** Active policy names the mechanism, not a count or a fixed list.
  Adding or removing a published crate is a manifest change; changing this
  policy needs a new ADR. Earlier decisions remain the record of why each crate
  entered the set, but their active wording defers the set and order to the
  manifests and this ADR. Historical changelog entries keep their dated
  record.

## Consequences

- The release script, help output, and manifests cannot disagree about
  membership or order; a disagreement fails before any upload.
- A new published crate updates its manifest and any per-crate context, without
  editing a central crate list or incrementing an ordinal.
- Packaging breakage in any published crate is caught before the first crates.io
  upload, but not until the release is published.
- `cargo metadata` becomes a prerequisite for release and packaging checks,
  which the workspace already has wherever Cargo runs.
