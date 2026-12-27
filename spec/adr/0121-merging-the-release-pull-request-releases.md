---
type: Architecture Decision Record
title: "ADR-0121: Merging the release pull request starts the release"
description: Workflows create the draft and the tag when the release pull request merges, and publish the GitHub release after the crates, so nothing of a release runs on the owner's machine and one approval stands before anything public.
tags: [spec, adr, release, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0121: Merging the release pull request starts the release

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0081](0081-release-binaries-built-in-ci.md) · [ADR-0114](0114-crates-are-published-by-the-release-workflow.md)

## Context

Since [ADR-0114](0114-crates-are-published-by-the-release-workflow.md) the binaries and the crates come from a workflow, and the owner's machine
still compiled the crates from their packages, created the draft and the tag, and published the release. None of that needs the machine: the
tags carry no signature, and GitHub signs the release commit when it squash-merges the pull request.

What a workflow pushes or publishes with its own token starts no other workflow. Starting one by name is the exception.

## Decision

1. **The release skill ends at the release pull request.** It runs in any clean checkout, a cloud session included.
2. **Merging it starts the release.** `tag-release.yml` runs on `main` when `docs/versions.json` changes. When the commit is a release commit it
   creates the draft and the tag, and starts `release.yml` by name on that tag.
3. **`release.yml` compiles the crates from their packages**, next to the four builds, on the release branch and on the tag. The owner allows this job
   15 minutes, as for the builds.
4. **`release.yml` publishes the GitHub release** after the crates, and starts the docs deployment by name.
5. **The owner's approval of the environment `release` is the one gate.** Nothing is public before it. After it, every step can be run again.
6. **The outcome is a comment on the release pull request**, because GitHub tells only whoever started a run how it ended, and that is a bot.

## Alternatives Considered

- **A button after the merge** starts the release. It adds a step and protects nothing, since the approval comes later. The owner chose the merge.
- **Writing the changelog in a workflow.** It needs a model's API key in GitHub, and the checks of a pull request that a workflow opens wait for an approval.
- **A personal token or a GitHub App**, so that the tag starts the build by itself. That is a lasting secret with more rights than the job's own token.
- **One workflow for all of it, run on `main`.** The environment admits only `v*` tags, and the attestations name the tag. Both hold only for a run on the tag.

## Consequences

- **Whoever can merge to `main` can start a release**, and only the owner can let it out.
- **The tags are made by `github-actions[bot]`**, without a signature, as before.
- **No workflow can check that immutable releases are on**, since only an administrator may read the setting. The skill checks it before the pull request, and
  the last job fails when the published release is not immutable, which is too late for that release.
- **The title of the pull request matters.** A merge under another title releases nothing until someone starts it by hand.

## Revisit When

- The compile job passes 13 minutes in good runs.
- Someone other than the owner can merge to `main`.

## Related

[ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0081](0081-release-binaries-built-in-ci.md) · [ADR-0114](0114-crates-are-published-by-the-release-workflow.md) · [Distribution and updates](../tech/distribution.md#how-a-release-is-made)
