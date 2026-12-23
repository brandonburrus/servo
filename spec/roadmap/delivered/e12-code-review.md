---
type: Roadmap
title: "E12 Code review remediation: delivered"
description: "Finished features and slices of the Code review remediation epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E12 — Code review remediation: delivered

**Index**: [Roadmap](../../ROADMAP.md)

- [x] **F123 — Code review remediation**
  - [x] **S504** — Re-verify every review finding at current HEAD and record the owner decision keeping three CI jobs advisory.
  - [x] **S505** — Add CI containment and invariants, supply-chain and plugin dependency checks, OTLP feature, and harness cleanup.
  - [x] **S506** — Derive publishing from manifests, add preflight and dist profile, accept shipped ADRs, and pin tooling.
  - [x] **S507** — Triage every unverified review lead with a reproducing test or an ADR-recorded residual risk.
  - [x] **S508** — Apply independent security and robustness fixes across config, broker, Git, MCP, CLI, and context matching.
  - [x] **S509** — Bind trust to content hashes, narrow project config keys, and stop projects raising limits or cost caps.
  - [x] **S483** — Harden sandbox defaults for reads, environment, lookups, approvals, workspace denies, and private temp directories.
  - [x] **S484** — Harden broker and redaction boundaries, dispatcher authentication, spill redaction, and credential handling.
  - [x] **S485** — Neutralize MCP and secret-prefix abuse, validate project definitions, centralize escaping, and gate verb access.
  - [x] **S486** — Bound shell output, add child unwind boundaries, isolate hook mutations, handle signals, and unify supervision.
  - [x] **S487** — Make storage crash-durable, gate newer schemas, unify metadata recovery, version replay encoders, and atomic blobs.
  - [x] **S488** — Bound provider timeouts, fix indexing and config edits, redact child output, detect shims, and version JSON.
  - [x] **S489** — Fix compaction backoff, context-file parsing and walk budgets, worktree ignored files, budgeting seed timestamps, and plugin process/cwd/path seams.
  - [x] **S490** — Tag MCP connections by generation, coordinate OAuth refresh, bound failure backoff and timeouts, and cover the 2026-07-28 MCP response shapes.
  - [x] **S491** — Make protocol types non-exhaustive, preserve unknown events, version compatibility, and snapshot schemas.
  - [x] **S492** — Introduce per-point typed hooks, host-only APIs, explicit priority phases, split error taxonomy, and remove plugin-specific seams.
  - [x] **S493** — Split session handle and manager roles, add SDK testing, feature-gate the SDK, and use content blocks.
  - [x] **S494** — Add torn-tail property tests, determinism checks, benchmarks, fuzz targets, and eval harness CI.
  - [x] **S495** — Remove blocking I/O, share HTTP clients, reduce copies, cache snapshots, bound startup, and load MCP lazily.
  - [x] **S496** — Preserve the bench evidence while optimizing TUI parsing, caching, virtualization, mouse coalescing, idle frame skipping, and tool-call folding.
  - [x] **S497** — Extract a pure transcript reducer, separate committed and transient payloads, and decompose session and store concerns.
  - [x] **S498** — Add an SDK store reader, unify session assembly and driver paths, and delete the dead headless path.
  - [x] **S499** — Consolidate verbs, plugin seams, loading, rendering, input, config, telemetry, and provider code; shared report renderers and a sandbox policy type are accepted risks. ([ADR-0050](../../adr/0050-accepted-review-risks.md))
  - [x] **S500** — Read session logs through the SDK and share one budgeting tally; plugin state, plugin helpers, and the MCP HTTP fork are accepted risks. ([ADR-0050](../../adr/0050-accepted-review-risks.md))
  - [x] **S501** — Split the large inline test modules into `tests.rs` files across the workspace.
  - [x] **S502** — Close out the spec and docs with one-line roadmap slices, spec lint, shipped-only docs, and updated agent guidance.
