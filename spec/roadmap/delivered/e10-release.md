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
