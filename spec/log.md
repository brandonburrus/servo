# Log

## 2026-12-13

- Applied the spec audit. Sandboxing is M3, never the MVP: [ADR-0007](adr/0007-sandbox-as-pluggable-executor.md)
  places `seatbelt` in M3 and Linux and containers in M7, and
  [M1](ROADMAP.md#milestones) still gates on an unsandboxed local executor.
- Remapped ADR milestone references onto the current plan and replaced the ones
  that read as commitments with a deliverable ID. [The index](adr/index.md)
  records how to read them.
- Deferred spend limits and automatic compaction out of the daily-driver gate
  into the plugins `F12` and `F11` under a new `M10`, with no default cap and no
  automatic compaction in core. `M3` no longer requires `F12`.
- Added the missing deliverables the audit exposed: `F104` (local diagnostic log
  and rotation) and `F105` (command surface conventions), plus `S373`–`S378`.
- Split the [config](tech/config.md) example into what loads today and the keys
  the schema still refuses, softened [inspectability](product/requirements.md#inspectability)
  to the stored parsed reply, marked `logs/servo.log` planned, and fixed the
  remaining `servo`-in-prose capitalizations.
- Split `product-spec.md` and `tech-spec.md` into a [PRD](PRD.md), an
  [architecture](ARCHITECTURE.md) overview, and topic files under
  [`product/`](product/index.md) and [`tech/`](tech/index.md). No content was
  removed; sections moved to the topic that owns the contract.
- Converted the tree to an Open Knowledge Format v0.3 bundle: root
  [index](index.md), per-directory indexes, a [roadmap](ROADMAP.md) concept, and
  frontmatter on every concept including the [ADRs](adr/index.md). Replaced
  `spec/README.md` with `spec/index.md` and `spec/adr/README.md` with
  `spec/adr/index.md`.
- Every concept is `status: draft` and unverified. Nothing was added to
  `verified`: the split was a move, not a review.

## 2026-12-12

- Replaced the roadmap's dual-surface rule with a pattern. CLI-plus-slash
  delivery is for operations that manage persistent state a frontend must reach
  (plugins, MCP servers, automations, providers); most commands ship once.
- Capitalized the product name to **Servo** in prose across the bundle, the
  root README, and `AGENTS.md`. Command names, paths, crate names, and code
  spans stay lowercase, because those are the binary and filesystem identifiers.
