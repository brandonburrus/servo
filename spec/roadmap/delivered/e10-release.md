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
  - [x] **S200** — `task build:musl` cross-builds the configured Linux musl targets for eval containers and release artifacts when Zig and the targets are installed.
  - [x] **S261** — `task check`, `task build`, and `task build:release` type-check or build the workspace in the selected profile.
  - [x] **S262** — `task fmt`, `task fmt:check`, and `task lint` format, check formatting without writing, or run Clippy with warnings denied.
  - [x] **S263** — `task test`, `task test:doctests`, and `task test:e2e` run their Rust suites; `task snap` reviews snapshots and `task bench` invokes workspace benchmarks.
  - [x] **S264** — `task deny` audits licenses and advisories; `task deps:rule` verifies the plugin dependency boundary.
  - [x] **S265** — `task run -- ...` runs the local Servo binary with the supplied CLI arguments.
  - [x] **S266** — `task evals:sync`, `task evals:lint`, `task evals:fmt`, and `task evals:test` manage the eval dependencies, lint/format, and Python checks. They do not run a Harbor baseline.
- [x] **F78 — Hosted verification** (M2) ([CI workflow](../../../.github/workflows/ci.yml), [gate policy](../../tech/quality.md))
  - [x] **S206** — The offline gate runs on every PR without live provider credentials: the `Format`, `Lint`, `Dependency audit`, `Test`, and `End-to-end` jobs. No job reads a provider key, so a fork PR runs the same checks as a branch.
- [x] **F107 — Coverage reporting and per-crate floors** (M2) ([CI workflow](../../../.github/workflows/ci.yml), [checker](../../../scripts/check-coverage.py), [gate policy](../../tech/quality.md))
  - [x] **S445** — Measure line coverage with `cargo llvm-cov nextest` over the suite `task test:unit` runs, excluding `servo-agent-e2e` by package (`--exclude servo-agent-e2e`) so its `servo-fixture` binary is neither built nor reported uncovered.
  - [x] **S434** — Gate each crate, not the workspace total: `servo-agent-core` holds 95% and every other crate 85%, compared as integers so 84.995% fails an 85% floor, and a crate with no executable lines is skipped. `servo-agent-fixture-plugin` is reported without a floor because it is test-only.
  - [x] **S435** — Keep the numbers in the repository: the job appends the per-crate table to the run summary and uploads the lcov and HTML report as an artifact. A crate under its floor fails with the covered lines it still needs.
  - [x] **S436** — Reproduce the gate locally with `task coverage`, which runs `task coverage:collect` and then the checker, and needs the `cargo-llvm-cov` pin and the `llvm-tools-preview` component that `task setup` installs.
- [x] **F119 — Public documentation site** (M12) ([docs](../../../docs), [tech spec](../../tech/docs-site.md))
  - [x] **S448** — Build an Astro site at `getservo.dev` covering concepts, tutorials/cookbook guides, and manual reference for the CLI, configuration, session protocol, and plugin SDK, with Pagefind search and a reading-first visual system.
  - [x] **S449** — Serve the current release at `/docs/...` and frozen older editions at `/v/<version>/...`, driven by `versions.json`, with version-aware link rewriting, a slug-preserving version switcher, and archive/release tooling that refuses unsafe transitions.
  - [x] **S450** — Gate docs changes with type-checking, Node tooling tests, a production build, and static link/artifact verification (`task docs:check`), and run them in the `Docs` job.
  - [x] **S451** — Publish `docs/dist` to GitHub Pages through the `github-pages` environment with the `getservo.dev` custom domain when a GitHub release is published or on manual dispatch.
