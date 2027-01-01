---
type: Roadmap
title: "E10 Release Tooling: delivered"
description: "Finished features and slices of the Release Tooling epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E10 — Release Tooling: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e10-release.md](../open/e10-release.md)

- [x] **F74 — Local build and verification** (M1) ([tasks](../../../Taskfile.yml), [setup guide](../../../AGENTS.md#commands))
  - [x] **S198** — `task` and `task --list` expose the contributor task index. `task setup` installs the pinned toolchain, Cargo tools, and eval dependencies.
  - [x] **S199** — `task verify` is the local pre-commit check for formatting, lint, tests, license/advisory checks, and the plugin dependency rule.
  - [x] **S200** — Make `task build:musl` cross-build configured Linux musl targets when Zig and targets are installed.
  - [x] **S261** — `task check`, `task build`, and `task build:release` type-check or build the workspace in the selected profile.
  - [x] **S262** — `task fmt`, `task fmt:check`, and `task lint` format, check formatting without writing, or run Clippy with warnings denied.
  - [x] **S263** — Provide `task test`, doctests, e2e, snapshot review, and workspace benchmarks.
  - [x] **S264** — `task deny` audits licenses and advisories; `task deps:rule` verifies the plugin dependency boundary.
  - [x] **S265** — `task run -- ...` runs the local Servo binary with the supplied CLI arguments.
  - [x] **S266** — Provide eval dependency, lint, format, and test tasks without running Harbor baselines.
- [x] **F78 — Hosted verification** (M2) ([CI workflow](../../../.github/workflows/ci.yml), [gate policy](../../tech/quality.md))
  - [x] **S206** — Run offline PR gates without provider credentials so forks receive the same checks.
- [x] **F107 — Coverage reporting and per-crate floors** (M2) ([CI workflow](../../../.github/workflows/ci.yml), [checker](../../../scripts/check-coverage.py), [gate policy](../../tech/quality.md))
  - [x] **S445** — Measure coverage with `cargo llvm-cov nextest`, excluding the E2E package.
  - [x] **S434** — Gate per-crate coverage at 95 percent for core and 85 percent elsewhere with integer comparison.
  - [x] **S435** — Publish per-crate coverage summaries and reports, failing with the lines each crate still needs.
  - [x] **S436** — Reproduce coverage locally with `task coverage` using the pinned llvm-cov and tools component.
- [x] **F119 — Public documentation site** (M13) ([docs](../../../docs), [tech spec](../../tech/docs-site.md))
  - [x] **S448** — Build the Astro documentation site with concepts, guides, reference, Pagefind search, and a reading-first design.
  - [x] **S449** — Serve current and frozen versioned docs with version-aware links, slug-preserving switching, and guarded archives.
  - [x] **S450** — Gate docs with type checks, tooling tests, production build, and link and artifact verification.
  - [x] **S451** — Publish built docs to GitHub Pages at `getservo.dev` on releases or manual dispatch.
- [x] **F75 — Distribution and first run** (M13) (P2) ([ADR-0081](../../adr/0081-release-binaries-built-in-ci.md), [spec](../../tech/distribution.md))
  - [x] **S201** — Build macOS and Linux musl binaries in CI from the release tag, with checksums and attestations, into a draft release that `/release` checks and publishes.
  - [x] **S890** — Publish the crates from the release workflow through crates.io trusted publishing, after the draft is checked. ([ADR-0114](../../adr/0114-crates-are-published-by-the-release-workflow.md))
  - [x] **S711** — Install a release binary with a script at `getservo.dev/install.sh` that checks it, uses no `sudo`, and edits no profile, and document each way to install.
- [x] **F76 — Self-update** (M13) (P2) (after `F75`, `F136`) ([ADR-0081](../../adr/0081-release-binaries-built-in-ci.md), [spec](../../tech/distribution.md#servo-update))
  - [x] **S203** — Check an update against the checksums of its release, over HTTPS from GitHub only, and keep the working installation on any failure.
  - [x] **S367** — Add `servo update [--check] [--version <v>]`, installing only on explicit request and leaving an installation by Cargo or from source alone.
  - [x] **S712** — Look for a newer version at most once a day from the terminal and show one line, unless `update.check` is off.
- [x] **F205 — Automatic updates** (P2) (after `F76`) ([ADR-0133](../../adr/0133-the-owner-can-have-updates-installed.md), [spec](../../tech/distribution.md#automatic-updates))
  - [x] **S958** — Install a newer release from the terminal with `/update`, keeping the version that runs for its sessions.
  - [x] **S960** — Install what the daily check finds when the owner turned on `update.auto`, with `/update auto [on|off]` to show and switch it.
  - [x] **S1149** — Move each session to the installed version once it is idle, with the terminal that shows it, and end one that nobody has open after 15 minutes. ([ADR-0186](../../adr/0186-idle-sessions-move-to-a-new-version.md), [spec](../../tech/detached-sessions.md#moving-to-a-new-version))
- [x] **F173 — Uninstall** (M13) (P3) (after `F76`) ([spec](../../tech/distribution.md#servo-uninstall))
  - [x] **S791** — Remove Servo and what it installed with `servo uninstall`, keeping the owner's data unless `--data` is given and never deleting a worktree that holds work.
- [x] **F193 — Releases without the owner's machine** (P2) (after `F75`) ([ADR-0121](../../adr/0121-merging-the-release-pull-request-releases.md), [spec](../../tech/distribution.md#how-a-release-is-made))
  - [x] **S909** — Do the mechanical part of a release pull request with one script that can be run again.
  - [x] **S910** — Start the release when its pull request merges: the draft, the tag, and the build on that tag.
  - [x] **S911** — Compile every crate from its package in CI, publish the GitHub release after the crates, deploy the docs, and comment the outcome on the pull request.
- [x] **F156 — GitHub Action** (after `F75`, `F91`) ([spec](../../tech/github-action.md))
  - [x] **S713** — Run a task in a workflow with `getservo/servo-action@v<version>`, installing the Servo of the same version and applying the run's limits.
  - [x] **S714** — Refuse a run that someone without write access started or whose code is not the repository's own, unless `allow-untrusted` is set, and never give Servo a GitHub token.
  - [x] **S715** — Return the answer, status, cost, and a patch as outputs and an artifact.
  - [x] **S716** — Post the answer or open a draft pull request from a job without a model with `getservo/servo-action/publish`, or directly when the workflow asks for it.
  - [x] **S1033** — On a Linux runner, keep Servo and its commands from root, the runner's token and files, and later steps, and close Servo's own process to other programs ([ADR-0162](../../adr/0162-the-action-keeps-servo-apart-from-its-job.md)).
  - [x] **S1034** — Publish each release's action in `getservo/servo-action` under the same version, from a workflow there.
