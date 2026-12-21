---
type: Architecture Decision Record
title: "ADR-0031: Prices come from config first and the models.dev catalog second, and the budget prices the cache"
description: Ship F118 by caching the models.dev prices beside the context windows, resolving a model's price in the SDK's PriceTable with explicit values replacing the catalog's, pricing cache reads and writes and context tiers in the budget's cost, and extending servo usage additively.
tags: [spec, adr, config, plugins]
status: stable
generated: { by: "claude-code/sonnet-5-5", at: "2026-12-19T00:00:00Z" }
---

# ADR-0031: Prices come from config first and the models.dev catalog second, and the budget prices the cache

**Status**: Accepted
**Date**: 2026-12-19
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md)

## Context

`F12` priced a reply only from an explicit `providers.<name>.pricing`, so a model
nobody priced added nothing to a cost cap, and `input_tokens` was priced in full
at the input rate even though a provider bills the cached part of it for less
(a known ceiling of [ADR-0029](0029-publish-the-budgeting-plugin.md)).
`F118` closes both.

The catalog it needs is already cached: `S456` fetches models.dev once a day into
`<servo home>/cache/models-dev.json` for a model's context window. The same
catalog states each model's price, its cache read and write rates, and the
context sizes past which a request is charged more (measured 2026-12-19: about
7.1 MB and 10,273 models, 1,089 of them with tiers). Three questions followed:
where the price is resolved, what a stated value does to an inferred one, and
what the cost of a reply is once the cache and the tiers are in it.

## Decision

Ship `S447` (infer the price) and `S468` (explicit cache rates, and the cost
surfaces that use them) together.

- **One catalog, one file.** `ContextWindows` becomes `ModelCatalog`
  (`Config.context_windows` becomes `Config.catalog`). The cache file gains a
  `prices` key beside `windows`, in USD per million tokens, and the fetch, the
  once-a-day attempt bound, the 16 MiB body cap, and the rule that a session
  reads only the file are unchanged. A cache that holds no priced model counts as
  stale (one without `prices` included), a refresh fails only when the catalog lists
  neither windows nor a priced model, and a cache that cannot be read is an empty
  catalog, never an error. The cache converts to the SDK's `PriceCatalog` once, when
  it is read.
- **The table resolves, in the SDK.** `PriceTable::get` returns a model's `Pricing`
  from, in order, the model's `pricing`, the provider's, and the catalog's.
  `HostContext::pricing()` carries the catalog, and core builds the same table for a
  session's plugins, `servo usage`, and plugin listing, so every consumer prices
  alike. Plugins stay dependent on the SDK alone.
- **A stated price replaces the catalog's entirely.** A `pricing` block, a zero one
  included, drops the catalog's cache rates and tiers for that model: stating a price
  is a statement about the whole model, so a free model stated as free is never
  charged a tier it inherited. Config cannot state tiers, so a model priced
  explicitly is flat.
- **Cache rates refine and are resolved per rate.** `caching.read_per_mtok` and
  `caching.write_per_mtok` on a provider and under a model, user-only like
  `pricing`, resolve each on its own: the model's, else the provider's, else (only
  when the price is the catalog's) the catalog's, else the input rate. A stated rate is
  flat and replaces the catalog's in the base and in every tier. A rate with no price to
  refine prices nothing and is not an error.
- **A tier prices the whole request.** A tier is a threshold on `input_tokens`: a
  request with more input than it pays the tier's rates for every token, not a band
  above it. A tier that is malformed or is not a `context` tier leaves the whole model
  unpriced, because a tier dropped silently would understate a spend cap. A tier that
  names no cache rate charges those tokens at its own input rate. The legacy
  `context_over_200k` key and the reasoning and audio rates are ignored, because usage
  cannot separate those tokens.
- **A listing with no usable price is kept, and it vetoes.** A model the catalog lists
  without a usable price (no `cost`, a rate that is not a price, or a tier that cannot
  be read) stays in the `PriceCatalog` as a listing with no price, and the cache file
  writes it as `null`. It is final for its own provider, which has no price for it and
  never another provider's. It also vetoes the agreement on its model id: a provider
  name the catalog does not use is priced from a model id only when every provider that
  lists it has a usable price and they all agree. Dropping the listing instead let a
  flat price from another provider stand in for a model whose real price carried the
  tier that was rejected, which undercounts the spend cap the rejection protects.
- **The cost of a reply splits the input.** Cached and written tokens are parts of
  `input_tokens` ([ADR-0029](0029-publish-the-budgeting-plugin.md), `S349`). Read
  tokens are clamped to the input and written tokens to what is left of it, and the
  fresh remainder is charged at the input rate, the reads at the cache read rate, the
  writes at the cache write rate, and the output at the output rate, all at the rates
  of the tier the request's `input_tokens` falls in, in the exact units the budget
  already counts in. The estimate before a request cannot know whether it will hit,
  so it prices all of the input at the input rate of its tier.
- **`servo usage` grows additively.** The table gains `CACHE READ`, `CACHE WRITE`,
  and `HIT RATE` after `OUTPUT`, and each JSON row and the total gain `cached_tokens`,
  `cache_write_tokens`, and `cache_hit_rate`, each null when no request in it reported
  the figure. `schema_version` stays 1, because a reader that ignores keys it does not
  know keeps working. The hit rate is the cache reads over the input of the requests
  that reported them.
- **A bash tool call is not shown the cache figures.** `servo usage` stays allowed
  under `SERVO_BASH`, but there the report is built as if no request had reported
  cache tokens: `CACHE READ`, `CACHE WRITE`, and `HIT RATE` are `-` (null in the JSON),
  the columns and keys stay, and the cost prices all of the input at the input rate. A
  hit rate, or a cost that fell with hits, would let the model read whether a request
  hit, which `S350` rules out. The budget's cap is unchanged, because the model is never
  told its budget, and a person at a terminal sees every figure.
- **An unknown price stays quiet.** A model the table cannot price, because nothing
  states it, the catalog does not list it, or the cache is missing, adds nothing to
  `cost`, shows `-` in `servo usage`, and earns one warning under a cost limit. No
  turn fails for want of a price, and an unreachable catalog is retried once a day.

## Alternatives Considered

### A separate cache file for prices

- **Pros:** The window cache keeps its small shape.
- **Cons:** One 7 MB body fetched twice, or split on write; two staleness clocks and
  two attempt records for one catalog.
- **Why rejected:** One fetch and one bound serve both fallbacks.

### Let a stated price keep the catalog's cache rates and tiers

- **Pros:** Stating only the input and output rate would inherit the rest.
- **Cons:** A stated price could not say "this model is flat", and zeros stated for a
  free proxy would silently charge a tier.
- **Why rejected:** A stated value must mean what it says; the cache rates are the
  separate keys that refine it.

### Price a request at the base rates and ignore tiers

- **Pros:** No tier handling, a smaller catalog in memory.
- **Cons:** A request past a tier boundary is charged at a rate the provider no longer
  applies, so a cost cap understates the spend for exactly the long requests that cost
  the most.
- **Why rejected:** A cap that undercounts is worse than one that does not count.

### Let each consumer read the cache itself

- **Pros:** No price table in the host context.
- **Cons:** A plugin would read a core file format, and the budget and the usage report
  could price one model two ways.
- **Why rejected:** Plugins depend on the SDK alone ([ADR-0010](0010-publishable-crates.md)),
  and one table is one answer.

### Bump `servo usage --json` to `schema_version` 2

- **Pros:** A consumer is told the shape grew.
- **Cons:** Every consumer breaks on a version it does not know for keys it does not
  need.
- **Why rejected:** The new keys are additive.

## Consequences

- **Easier:** A model nobody priced now counts toward a cost cap and shows a cost in
  `servo usage`, a provider that bills cache reads for less is charged for less, and a
  long request is charged at the tier it falls in. A person who wants a price stated
  states it, a zero included, and it is the whole price.
- **Harder:** The cache file now holds the prices of every listed model, and a `null`
  for each it could not price, and a session reads and converts it when it starts. A
  cap written for the old behavior binds sooner for models that were unpriced before.
  The first session on a machine, or one with the fetch turned off, has no cache, so a
  model the config does not price is not counted until a later session reads one.
- **Known ceilings** of what `cost` prices are listed under Known Ceilings in
  [ADR-0029](0029-publish-the-budgeting-plugin.md), which this decision extends: a tier
  applies to catalog prices only, reports reprice stored usage at the prices now, the
  estimate before a request overstates a cache hit, and a provider named like a catalog
  provider but pointed at another endpoint is priced at the catalog's rates for that name.

## Revisit When

- Usage reports reasoning or audio tokens apart from input and output, which asks for
  the rates the catalog already carries and the cost math ignores today.
- A price must hold as the provider charged it, which asks for the price to be recorded
  on each reply instead of worked out when a report or a cap needs it.

## Related

[ADR-0010](0010-publishable-crates.md) · [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0029](0029-publish-the-budgeting-plugin.md) · [Tech spec: Config](../tech/config.md) · [Tech spec: Plugin system](../tech/plugin-system.md) · [Roadmap: F118](../ROADMAP.md)
