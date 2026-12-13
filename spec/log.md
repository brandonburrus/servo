# Log

## 2026-12-13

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
