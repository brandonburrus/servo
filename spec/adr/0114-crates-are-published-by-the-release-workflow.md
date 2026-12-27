---
type: Architecture Decision Record
title: "ADR-0114: The release workflow publishes the crates"
description: The workflow that builds the binaries also publishes the crates, signed in to crates.io through trusted publishing, once the draft release is checked.
tags: [spec, adr, release, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0114: The release workflow publishes the crates

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amended by**: [ADR-0121](0121-merging-the-release-pull-request-releases.md)
**Amends**: [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0081](0081-release-binaries-built-in-ci.md)

## Context

The release skill publishes the crates from the owner's machine, with a crates.io token that is stored there and does not expire
([ADR-0014](0014-local-releases-with-the-release-skill.md)). Since [ADR-0081](0081-release-binaries-built-in-ci.md) a release waits for a
workflow anyway, which builds the binaries from the tag. The owner has set up trusted publishing on crates.io for every crate, bound to the
workflow `release.yml` and the GitHub environment `release`.

ADR-0014 turned trusted publishing down for two reasons. Each new crate needed a first publish by hand and a setup of its own, and the version
and changelog did not go through a pull request. The release pull request has stayed since, and the owner now approves every new crate.

## Decision

1. **The last job of `release.yml` publishes the crates**, after the draft holds the five files and has passed
   `scripts/release-assets.py check`. That check runs in the workflow, because nothing that follows it can be taken back.
2. **It signs in with GitHub's identity token**, for which crates.io gives a short-lived one. No crates.io token is stored in GitHub, and none is
   needed on the owner's machine.
3. **The job runs in the environment `release`.** Its rules, which are GitHub settings, say who has to approve and which tags may use it.
4. **The crates are compiled from their packages before the tag, by the skill**, and only packaged again in the workflow. Compiling all of them
   takes longer than a job may.
5. **A new crate needs the owner's approval**, a first version published by the owner by hand, and trusted publishing set up for it. Both the preflight
   and the job refuse to start while crates.io does not know one of the crates.
6. **The skill still does the rest**: the release pull request, the draft, the tag, and publishing the GitHub release.

## Alternatives Considered

- **Keep publishing from the owner's machine.** Nothing to set up for a new crate, but a release needs that machine, and its token can publish every
  crate until someone revokes it.
- **A workflow of its own, started when the GitHub release is published**, as in [ADR-0012](0012-publish-releases-with-oidc.md). The release would be public
  before its crates, and a failure would leave it so.
- **Publish the GitHub release from the workflow too.** What a workflow publishes with its own token starts no other workflow, so the docs would not be deployed.

## Consequences

- **Who can push a `v*` tag can publish Servo's crates**, once there is a draft for it, unless the environment asks for an approval. Before, that took the
  owner's token.
- A release can be made from any machine with a signed-in `gh`.
- Renaming the workflow file or the environment breaks publishing until each crate's setting on crates.io is changed.
- A release candidate publishes a version of every crate too. It cannot be taken back, and `cargo install servo-agent` does not pick it.

## Revisit When

- The job gets close to its 10 minutes, or crates.io's limit of 30 versions at once makes it wait.
- crates.io can create a crate through trusted publishing.

## Related

[ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0042](0042-published-set-from-manifests.md) · [ADR-0081](0081-release-binaries-built-in-ci.md) · [Distribution and updates](../tech/distribution.md#how-a-release-is-made)
