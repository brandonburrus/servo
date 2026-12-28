---
type: Architecture Decision Record
title: "ADR-0081: Release binaries are built in CI and updates are checked by checksum"
description: A workflow started by the release tag builds and attests the binaries into a draft release that the release skill checks and publishes, and servo update trusts the release's own checksums, with no signing key.
tags: [spec, adr, release, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0081: Release binaries are built in CI and updates are checked by checksum

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amended by**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0088](0088-the-linux-app-is-electron-and-needs-no-server.md) · [ADR-0114](0114-crates-are-published-by-the-release-workflow.md) · [ADR-0121](0121-merging-the-release-pull-request-releases.md)
**Amends**: [ADR-0014](0014-local-releases-with-the-release-skill.md)

## Context

A release publishes crates from the owner's machine and creates a GitHub release with no files
([ADR-0014](0014-local-releases-with-the-release-skill.md)). Binaries for four targets (`F75`) and a
command that installs them (`F76`) raise two questions: where the binaries are built, and what makes
`servo update` believe a file before it runs it as the owner.

## Decision

1. **A GitHub Actions workflow builds the binaries when the release tag is pushed**, and uploads them
   with their checksums and an attestation to a draft release. The release skill creates the draft,
   checks the files, and publishes it. Everything else in ADR-0014 stays local, publishing the crates
   included.
2. **The tag and the build come before the crates.** ADR-0014 published the crates first and tagged last.
   A crates.io version cannot be taken back, so now nothing final happens until the binaries exist.
3. **The repository uses immutable releases**, so what was published cannot be changed.
4. **`servo update` and the install script trust the release's `SHA256SUMS`**, fetched from GitHub over
   HTTPS. No signing key exists.

The details are in [distribution and updates](../tech/distribution.md).

## Alternatives Considered

- **Building on the owner's machine**, in the release skill. No CI change, but the files would depend on
  that machine's state, and nobody else could tell what they were built from.
- **A signature over the checksums**, with the public key in every Servo and the private one in 1Password.
  It is the only option here that holds when the GitHub account is taken over. The owner declined it:
  one more step for each release, and a lost key would mean that everyone installs again by hand.
- **Checking the attestation in `servo update`.** It needs a large verification library, and still trusts
  whoever can push a tag.

## Consequences

- **A hijacked GitHub account can ship an update that every Servo accepts.** The spec says so. The daily
  check only shows a line, so such an update still needs the owner to run `servo update`.
- **The attestation is for people**, who can check a file by hand. Servo does not read it.
- **A release now waits for a workflow.** A fault found there leaves a tag whose version was never
  published, and the next release takes the next number.
- **macOS binaries carry no Apple signature**, so a file from a browser needs one command, and macOS may
  ask for keychain access again after an update.

## Revisit When

- Servo has users the owner does not know. A signing key is then worth its cost, and has to be in a
  release before any update can require it.
- Someone cannot install because of the missing Apple signature, or the repeated keychain question
  becomes a complaint.
- GitHub's hosted runners stop building one of the four targets.

## Related

[ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0088](0088-the-linux-app-is-electron-and-needs-no-server.md)
