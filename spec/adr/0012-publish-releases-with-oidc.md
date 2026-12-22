---
type: Architecture Decision Record
title: "ADR-0012: Publish crates from a GitHub Release with crates.io Trusted Publishing"
description: Publish the four crates from a GitHub Release using crates.io Trusted Publishing over GitHub OIDC, with a manual first-release bootstrap.
tags: [spec, adr]
status: deprecated
superseded_by: 0014-local-releases-with-the-release-skill.md
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-14T00:00:00Z" }
---

# ADR-0012: Publish crates from a GitHub Release with crates.io Trusted Publishing

**Status**: Superseded by [ADR-0014](0014-local-releases-with-the-release-skill.md)
**Date**: 2026-12-14
**Deciders**: @brandonburrus
**Depends on**: [ADR-0010](0010-publishable-crates.md)

## Context

The four crates named in [ADR-0010](0010-publishable-crates.md) are release-ready
at `0.1.0`, but publishing them by hand is a repeatable sequence of four
`cargo publish` calls with waits between them while crates.io indexes each
version. A long-lived crates.io token stored as a GitHub secret would make that
sequence automatable, but it is a credential that can publish every crate the
account owns and does not expire when a workflow is compromised.

crates.io Trusted Publishing replaces the stored token with a short-lived one
exchanged from a GitHub Actions OIDC identity token. It requires each crate to
already exist on crates.io and a matching Trusted Publisher configuration on the
crate, so the first release of every crate cannot use it. Automating later
releases also requires the published manifests to resolve cleanly outside the
workspace: a crate that depends on an unpublished test-only crate cannot be
published.

## Decision

Publish the four crates in dependency order from a GitHub Release, using
crates.io Trusted Publishing over GitHub OIDC.

- **Trigger:** `release: types: [published]` in
  `.github/workflows/release.yml`. Drafts do not publish. Both final releases
  tagged `v<major>.<minor>.<patch>` and prereleases tagged
  `v<major>.<minor>.<patch>-rc.<n>` publish. The job checks out the release tag
  and derives the crate version from it with `scripts/set-release-version.py`,
  which rejects a tag in any other shape, an `-rc` tag not marked prerelease, and
  a prerelease Release without an `-rc` tag. It rewrites `[workspace.package]`,
  the internal dependency constraints, and `Cargo.lock` to the tag version
  before building, so the tag is the source of truth and no workspace version
  bump is required.
- **Identity:** the `publish` job runs in a protected GitHub `release`
  environment with only `contents: read` and `id-token: write`. It exchanges the
  OIDC token for a short-lived crates.io token with
  `rust-lang/crates-io-auth-action@v1` and passes that as
  `CARGO_REGISTRY_TOKEN` to the publish step. No crates.io token is stored in
  GitHub.
- **Order and idempotency:** `scripts/publish-crates.sh` publishes
  `servo-agent-sdk`, `servo-agent-core`, `servo-agent-tui`, and `servo-agent`,
  in that order. Before each crate it checks the crates.io sparse index for the
  exact version and skips it if present, so rerunning a partially failed release
  resumes at the first missing crate. After each publish it polls the index until
  that version appears before starting the next dependent crate, with a bounded
  timeout and a clear failure. Publishing uses `cargo publish --locked -p`; the
  workflow passes `--allow-dirty` to the script to cover the version rewrite the
  checkout step just made, while a manual run stays clean-tree only.
- **Concurrency:** one non-cancelling `release` concurrency group prevents two
  releases from interleaving while the ordered sequence is running.
- **Published set:** only the four ADR-0010 crates set `publish = true`. Test-only
  and unshipped crates remain `publish = false`. `servo-agent` is split into a
  library (`servo_agent::run`) and a thin `servo` binary with no dependency on
  `servo-agent-fixture-plugin` or `servo-agent-testkit`; the fixture-enabled
  `servo-fixture` binary lives in the unpublished `servo-agent-e2e` crate.
- **Bootstrap:** the first `0.1.0` release is an owner action: publish the four
  crates manually with a temporary crates.io token, waiting for each version to
  appear in the index before the next; configure the GitHub `release`
  environment; add a Trusted Publisher to each crate for repository owner
  `brandonburrus`, repository `servo`, workflow `release.yml`, and environment
  `release`; then revoke the temporary token. Publishing the v0.1.0 GitHub
  Release afterwards exercises the workflow and skips the four versions that are
  already present. Future releases tag `v<version>`, mark rc tags as prereleases,
  and publish the GitHub Release; the workflow takes the version from the tag.

## Alternatives Considered

### Store a long-lived crates.io API token in GitHub secrets
- **Pros**: Works for the first publish too, and needs no per-crate setup.
- **Cons**: A stolen or leaked token can publish every crate the account owns; rotating it is manual; and a PR-triggered workflow could not use it safely.
- **Why rejected**: OIDC issues a short-lived, repository- and environment-scoped token with no durable secret to revoke.

### Trigger on tag push instead of a GitHub Release
- **Pros**: One fewer event to create.
- **Cons**: Tags can be pushed before the release is ready, and a tag does not distinguish a draft, prerelease, or final release.
- **Why rejected**: Publishing on the explicit `published` release event makes the owner's release decision the switch and keeps drafts and prereleases out.

### Run `cargo publish --workspace`
- **Pros**: One command instead of a script.
- **Cons**: It does not give the ordered sparse-index wait between dependent crates or the explicit skip/resume behavior, and it would attempt any crate that appeared publishable.
- **Why rejected**: The four-crate sequence needs a wait between each dependent version and idempotent reruns, which the script makes explicit.

### Publish the test-only crates too
- **Pros**: Removes the need to move the fixture binary out of the CLI.
- **Cons**: Ships test scaffolding as public API with no compatibility promise, and expands the published set beyond what ADR-0010 decided.
- **Why rejected**: The four-crate published set is enough for users and plugin authors, and keeping test crates unpublished keeps `servo-fixture` out of published dependencies.

## Consequences

- **Easier**: A final or prerelease GitHub Release publishes all four crates without a stored credential or a workspace version bump, a rerun after a partial failure finishes the sequence, and the tag/flag check stops a mismatch before anything is uploaded.
- **Harder**: Every release must use a supported tag shape and keep the GitHub prerelease flag aligned with the `-rc` suffix, a prerelease cannot be replaced after upload because crates.io versions are immutable, and a new publishable crate needs a manual first publish plus its own Trusted Publisher configuration before automation can cover it.
- **Follow-ups**: The owner performs the manual `0.1.0` bootstrap and configures the `release` environment and Trusted Publishers; `S213` stays open until that is done. Subsequent releases run through `S453`.

## Revisit When

- crates.io changes Trusted Publishing so the workflow, environment, or OIDC exchange differs.
- A new publishable crate is added, which needs its own bootstrap and Trusted Publisher entry.
- Release artifacts for platforms need the same trigger, at which point one workflow may fan out from the release event.

## Related

[ADR-0010](0010-publishable-crates.md) · [Quality gates and release](../tech/quality.md#rollout-and-observability) · [Roadmap: F81](../ROADMAP.md)
