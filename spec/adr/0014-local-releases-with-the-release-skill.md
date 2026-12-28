---
type: Architecture Decision Record
title: "ADR-0014: Release locally with the release skill"
description: Cut releases through a repository release skill that prepares one release PR and, after merge, publishes locally with cargo credentials before tagging and creating the GitHub Release.
tags: [spec, adr]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-17T00:00:00Z" }
---

# ADR-0014: Release locally with the release skill

**Status**: Accepted
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amended by**: [ADR-0081](0081-release-binaries-built-in-ci.md) · [ADR-0114](0114-crates-are-published-by-the-release-workflow.md) · [ADR-0121](0121-merging-the-release-pull-request-releases.md)
**Supersedes**: [ADR-0012](0012-publish-releases-with-oidc.md)
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md)

## Context

[ADR-0012](0012-publish-releases-with-oidc.md) automated publishing from a
published GitHub Release with crates.io Trusted Publishing. That arrangement
required a manual bootstrap for the first version of every crate, a GitHub
`release` environment, and a Trusted Publisher entry per crate before any
release could publish. It also published from the release tag without a release
PR, so the version bump, changelog, and docs archive were coordinated outside
the branch being released.

The owner decided to release from a clean local checkout instead: prepare the
release commit in a PR, merge it, then publish from `main` with local cargo
credentials before creating the tag and GitHub Release. The GitHub Release
remains the trigger for deploying the docs site, but it is created after the
crates are published. A repository skill keeps the version selection, changelog,
docs archive, manifests, publish, and tagging in one repeatable procedure.

## Decision

Release through the `release` skill at `.claude/skills/release/SKILL.md` and
remove `.github/workflows/release.yml`.

- **Clean and synced:** every phase starts only from a clean checkout with `HEAD`
  equal to `origin/main`. The branch name is not checked, so a linked worktree
  can release while another checkout holds `main`. The skill refuses a dirty tree
  and does not stash or reset.
- **Version selection:** the skill reads commits since the previous final
  `v<major>.<minor>.<patch>` tag, reviews what changed, and chooses a minor or
  patch bump. A breaking change (`!` or `BREAKING CHANGE:`) is classified by
  the change itself rather than forcing a major bump; major is used only when
  the owner explicitly asks for major. Prereleases use
  `v<major>.<minor>.<patch>-rc.<n>` only when explicitly requested.
- **Phase 1 — one release PR:** from a clean checkout synced to `main`, the skill checks tags
  and the crates.io sparse index for every published crate derived from the
  manifests, writes
  `CHANGELOG.md` and `docs/content/changelog/<slug>.md`, archives the outgoing
  docs with `task docs:archive`, advances `docs/versions.json` with
  `task docs:release -- <version> --date <date> --crates-published`, and runs
  `scripts/set-release-version.py` to bump the workspace version, internal
  dependency constraints, and `Cargo.lock`. It commits those files together as
  `chore: release v<version>` on a `release/v<version>` branch and opens a PR to
  `main`. Nothing is published or tagged in this phase.
- **Phase 2 — publish after merge:** from a clean checkout synced to `main` after the release
  PR merges, the skill confirms the merged release commit, changelog, and docs
  metadata, then runs `scripts/publish-crates.sh` with the owner's local cargo
  credentials. The script derives the published set and dependency order from the
  manifests, packages and verifies every published crate before the first
  upload, skips versions already in the sparse index, and waits for each version
  before its dependents. After every published crate is released, the skill pushes the annotated tag
  `v<version>` and creates the GitHub Release from the changelog body (with
  `--prerelease` for an rc). The published GitHub Release still triggers
  `.github/workflows/docs-pages.yml` to deploy the docs.
- **`cratesPublished` timing:** the release PR sets `cratesPublished: true` in
  `docs/versions.json` because the same PR is the only release commit and the
  docs deploy is anchored to the post-publish GitHub Release. If the PR is
  closed without publishing, the manifest change is reverted with a normal
  follow-up change.
- **Credentials:** publishing uses the owner's local cargo credential store or
  `CARGO_REGISTRY_TOKEN`; GitHub operations use `gh auth`. No crates.io secret is
  stored in GitHub, and no Trusted Publisher configuration is required.
- **Recovery:** published versions are immutable and never reused. A partial
  publish resumes by rerunning `scripts/publish-crates.sh` from a clean
  checkout synced to `main`; a missing GitHub Release is created from the tag and changelog without
  republishing. A new publishable crate sets `publish = true` in its manifest,
  and [ADR-0042](0042-published-set-from-manifests.md) derives its membership
  and order before its first release.

## Alternatives Considered

### Keep Trusted Publishing from a GitHub Release workflow

- **Pros:** Publishing has no durable crates.io credential in the environment,
  and a GitHub Release event initiates the release.
- **Cons:** Every new crate needs a manual first publish and Trusted Publisher
  setup before automation works, and the version bump, changelog, and docs
  archive are not part of a reviewed release PR.
- **Why rejected:** The owner wants releases driven by reviewed PRs from a
  clean checkout, with local credentials and no OIDC bootstrap per crate.

### Publish locally without a repository skill

- **Pros:** No skill or process documentation to maintain.
- **Cons:** Version selection, changelog style, docs archiving, manifest bumps,
  publish order, and tagging are easy to mismatch or partially repeat.
- **Why rejected:** The skill records the exact sequence and recovery rules,
  including the clean, synced checkout requirement.

### Tag and publish automatically when the release PR merges

- **Pros:** One merge completes the release without a second invocation.
- **Cons:** A merge-triggered workflow cannot use the owner's local cargo
  credentials and would need the Trusted Publishing bootstrap the owner is
  removing.
- **Why rejected:** Publishing stays an explicit local phase after the PR
  merges, with the tag and GitHub Release created only after all crates publish.

## Consequences

- **Easier:** Releases require no per-crate Trusted Publisher setup or GitHub
  `release` environment, and a release PR reviews the version, changelog, docs
  archive, and manifest changes together.
- **Harder:** The owner must run the skill from a clean, synced checkout with
  valid cargo and GitHub credentials, and publishing is a separate step after
  the release PR merges. Because `cratesPublished` is written before the crates
  are uploaded, closing a release PR after it sets that flag requires reverting
  the manifest change.
- **Follow-ups:** Remove `.github/workflows/release.yml`, update the release
  guidance in `AGENTS.md`, `docs/README.md`, and `spec/tech/quality.md`, and mark
  the ADR-0012 workflow deliverable as superseded. `S213` remains the publish
  task for the currently published crates.

## Revisit When

- crates.io Trusted Publishing or a merge-triggered release becomes preferable
  to local credentials.
- A new publishable crate or an additional release artifact needs its own
  bootstrap or tagging step.
- The docs deployment no longer triggers on a GitHub Release.

## Related

[ADR-0010](0010-publishable-crates.md) · [ADR-0013](0013-publish-the-secrets-plugin.md) · [Quality gates and release](../tech/quality.md#rollout-and-observability) · [Docs versioning](../../docs/README.md#versioning-and-releases) · [Roadmap: F81](../ROADMAP.md)
