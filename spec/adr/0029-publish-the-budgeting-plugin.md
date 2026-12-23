---
type: Architecture Decision Record
title: "ADR-0029: Publish the budgeting plugin and let it rebuild its totals from the session log"
description: Publish servo-agent-plugin-budgeting because the CLI links it, and settle how a plugin learns prices, the model in use, and what a resumed session already spent.
tags: [spec, adr]
status: stable
generated: { by: "claude-code/sonnet-5-5", at: "2026-12-18T00:00:00Z" }
---

# ADR-0029: Publish the budgeting plugin, and let it rebuild its totals from the session log

**Status**: Accepted, amended by [ADR-0031](0031-price-from-config-then-catalog-and-price-the-cache.md), [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md), and [ADR-0051](0051-stop-kind-and-plugin-cli-verbs.md), which amends the exit-code rule: `servo run` maps the stop kind, not the `budgeting` plugin id
**Date**: 2026-12-18
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0020](0020-publish-the-context-and-compaction-plugins.md) · [ADR-0022](0022-publish-the-context-files-plugin.md) · [ADR-0024](0024-publish-the-skills-plugin.md) · [ADR-0026](0026-publish-the-mcp-plugin.md) · [ADR-0028](0028-worktree-plugin.md)
**Amended by**: [ADR-0056](0056-subagents-are-background-jobs.md) · [ADR-0066](0066-compaction-keeps-the-conversation.md)

## Context

Servo has no spend or length cap: a model that keeps calling tools runs until a
person interrupts it ([quality](../tech/quality.md)). `F12` adds one as a plugin,
because the loop is fixed ([ADR-0003](0003-fixed-loop-drivable-sessions.md)) and a
plugin can already end a turn by returning `Stop` from a `TurnStart` or
`ModelRequest` hook. Three things the plugin needs, the contract could not yet
carry.

- **What a model costs.** A cost limit needs a price per model, and the config now
  states one (`providers.<id>.pricing`, `F12`/`S31`). A hook sees a request and a
  reply, not the config.
- **Which model a request goes to.** A reply carries usage but not a model, and a
  session can switch models, so pricing a reply needs the model the session is on
  when it arrives.
- **What a resumed session already spent.** A hook's state lives in memory and ends
  with the process. A cap that counted only the current process would let a
  session at its limit run again by being resumed.

The CLI links the plugin unconditionally, so `servo-agent` has a path dependency a
registry package cannot resolve unless the plugin is on crates.io, as with
[ADR-0013](0013-publish-the-secrets-plugin.md) and
[ADR-0024](0024-publish-the-skills-plugin.md).

## Decision

Publish `servo-agent-plugin-budgeting`, and give plugins the
prices and the model additively.

- **Published set:** `servo-agent-plugin-budgeting` sets `publish = true`, keeps the
  `servo-agent` prefix, the FSL-1.1-MIT license, and its own `LICENSE.md`, and
  depends only on `servo-agent-sdk` among workspace crates.
  [ADR-0042](0042-published-set-from-manifests.md) derives the published set
  and order from the manifests, placing it before `servo-agent`. The release
  procedure in [ADR-0014](0014-local-releases-with-the-release-skill.md) is
  otherwise unchanged.
- **Prices:** `HostContext::pricing()` returns the `PriceTable` the host built from
  the config and, since [ADR-0031](0031-price-from-config-then-catalog-and-price-the-cache.md),
  the cached models.dev catalog, empty when neither states a price. The plugin takes
  it when it registers, so a price change reaches a session with a reload, as every
  other setting does.
- **The model:** `SessionCtx::model()` returns the provider and model the session
  asks now, kept current by the host across a model switch and a reload.
- **Totals from the log:** the plugin reads `<servo_home>/sessions/<id>/events.jsonl`
  once for each registration of the plugin, at a session's first turn or request
  and again after a `/reload` (which registers it afresh and keeps its in-memory
  state, so the state names the registration it was built under), and counts the
  requests the log records. A reload that took the limits out and one that put them
  back therefore judge the cap from the log and not from totals that stopped at the
  first, and a reload prices what was spent at its own prices. That file is the documented session-files format, so the plugin reads a
  published contract, not core's internals. A cap holds across a resume because the
  log is the one record that survives the process. A fork starts with a copy of its
  source's records, so the records the copy carries are not the fork's spend and
  are skipped, by the `seq` the fork's `session.created` names.
- **A stop is a plugin `Stop`:** the loop stays fixed. The plugin ends a turn from
  `TurnStart`, and a request from `ModelRequest` at a priority after the plugins
  that rewrite the request, so it measures what will be sent. Core already records
  `turn.finished { reason: stopped, stopped_by }` and the surfaces already say who
  stopped the turn.
- **Exit 4:** a headless run whose turn ended `stopped` by the plugin id `budgeting`
  exits `4` and says the reason and how to resume on stderr. The frontend learns who
  stopped the turn from `stopped_by` on the turn it is handed (`Turn` in core, and
  `TurnOutcome` in the SDK, which becomes `#[non_exhaustive]` so the next field is not
  another break). The exit code keys on the plugin id and not on the reason's text,
  which is prose and free to change; any other plugin's stop keeps exiting `0`.
- **A project only tightens:** core enforces the narrow rules the `budgeting`
  manifest declares against what is already in effect, as amended by
  [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md): the
  manifest declares `limits.turns`, `limits.requests`, `limits.tokens`, and
  `limits.cost` as `Limit` rules and `predictive_stopping` as a `DefaultOn`
  rule, and core applies them per project layer before registration. A project
  may add a limit or lower one and may turn `predictive_stopping` on, and raising
  a limit, removing one (a `null`, or any value that is not a number no greater
  than the one in effect, over a limit the user set as a number), replacing the
  whole `limits` object, or turning `predictive_stopping` off is a config error
  naming the file and key. A repository must not lift a cap its owner wrote, and
  the merge lets a `null` replace a number while the plugin reads a `null` as no
  limit, so a limit is only kept by a number that is no greater. `-c` is the
  person's own command line and is not narrowed. Core does this because it is
  where project layers are merged; the plugin sees only the result.
- **Fail closed:** a log that cannot be read stops the turn with the reason, rather
  than letting a spend cap lapse because its input was unreadable. A missing log is
  a session that has not started, and counts as nothing. The plugin reads the log by
  the store's own rules, so a session is judged the way the store would judge it:
  a record is committed only once its newline is written, so whatever follows the
  last newline (a write a crash cut short, or one in flight) is ignored even if it
  happens to parse, and a newline-terminated line that is not a record, a blank one
  included, is corruption wherever it sits, the last line too, and is an error. The
  log is opened without following a symbolic link, as the store opens it, so a link
  in its place is unreadable (the hooks fail closed, and `servo usage` leaves the
  session out and names it) and cannot make another session's records count twice.
- **Limits:** `turns` (Servo turns that sent a request), `requests` (model rounds),
  `tokens` (input plus output), and `cost` (USD at the model's price, cache rates and
  context tiers included, [ADR-0031](0031-price-from-config-then-catalog-and-price-the-cache.md)), each
  optional. Cost is counted in whole units of a trillionth of a dollar (tokens times
  micro-USD per million tokens), the configured limit is converted once with
  rounding, and the stop and the usage report both use those units, so
  a cap is reached exactly: summed as floats, ten requests of $0.10 are
  0.9999999999999999 and a `$1.00` cap would let an eleventh out. A provider that
  reports no usage (an endpoint that ignores `stream_options.include_usage`)
  contributes zero to `tokens` and `cost`, so those caps never trip for it; the
  plugin warns once per model when a reply reports zero tokens under such a limit,
  and the usage report counts those requests in `no_usage_requests`. With none set the plugin registers only the reply recorder and no gate, so an install that never
  asked for a cap is unbounded and never stops on usage, as before. `predictive_stopping` (default on; a
  `null` is the default, as it is for a limit, so the plugin accepts what core
  lets a trusted project set) refuses a request whose estimated input would cross `tokens` or `cost`; output is
  unknowable before the reply, so a limit can still be overshot by one reply.
- **The model is not told its budget:** the plugin registers only `TurnStart`,
  `ModelRequest`, and `ModelResponse` hooks, and none writes to a tool result or the
  transcript. A stop ends the turn and reaches the person (the log's
  `turn.finished`, the exit code, stderr), never the model. Budgets are the owner's
  concern, not the model's, so a reminder of what is left is not offered, as a
  setting or otherwise (owner decision, 2026-12-18; see
  [Deferred](../ROADMAP.md#deferred)).
- **The usage report:** `servo usage` reports stored sessions by UTC day and model.
  The plugin owns reading, grouping, pricing, and rendering (a public `usage`
  module that takes the sessions' log paths and the configured prices), so the
  logic is testable without the CLI and reuses the reader the totals are rebuilt
  with, including its skip of a fork's copied prefix. The CLI, which already owns
  the session store, resolves which sessions to hand it and draws the table.

## Alternatives Considered

### Count in memory and ask the host for the history on a resume

- **Pros:** No file read in a hook.
- **Cons:** A new host API for a number the log already holds, and a second source
  of truth that can drift from it.
- **Why rejected:** The log is authoritative and already documented
  ([sessions](../tech/sessions.md)).

### Put the cap in core

- **Pros:** No new crate, and exit handling is local.
- **Cons:** Core would hold pricing and policy, and every install would carry a
  limit mechanism its owner may never use.
- **Why rejected:** Capabilities arrive as removable plugins
  ([ADR-0001](0001-single-bash-tool-progressive-disclosure.md)).

### Stop only after a limit is reached

- **Pros:** No estimate of a request's size, so no false stops.
- **Cons:** A request that would cross a cap by a large margin is sent anyway.
- **Why rejected:** The estimate is a floor on a certain cost, so refusing on it is
  right when it is over; the setting turns it off for an owner who prefers the
  other trade.

## Consequences

- **Easier:** An owner can cap a session, and a resumed session cannot reset its
  cap by restarting.
- **Harder:** Every published crate is held in step on each bump. The
  first hook of a session does a blocking file read that never yields, so no hook
  timeout can interrupt it and it holds the (current-thread) runtime for as long as
  one read and parse of the log takes: about half a second for a 150 MB log of
  200,000 records in a release build, once per session and again after each reload. A hook that faults turns
  enforcement off for the rest of the session, recorded as `plugin.error`.

## Known Ceilings

What the budget does not do today, each checked against the code, with the way up
where there is one.

1. A nested `servo run` started from the model's bash tool is its own session with
   a fresh budget, and `SERVO_CONFIG=/other.json servo run` can drop the limits,
   because `SERVO_BASH` is a guardrail and not containment; a real fix passes the
   parent's remaining budget down to the nested run.
2. Core-spawned child sessions (the compaction summarizer, future subagents) are
   budgeted on their own, and a budget-stopped child reaches its parent only as a
   turn that ended without a reply; the way up is the roll-up under Revisit When,
   and the stop reason carried in that error.
3. A round refused after the `ModelRequest` hook (an unsupported reasoning effort,
   a prompt or message blob that cannot be stored, or a request the provider cannot
   encode) counts as a request until the next resume or reload reseeds from the log, so a long
   interactive session of refused rounds can exhaust `requests` with none sent; the
   way up is to count where the loop commits `model.request`, which needs a seam
   that tells a plugin a request was sent.
4. Rounds that fail after the provider billed them, are interrupted, or are the
   failed attempts of a retry record no usage (a reply cut short with partial text
   is recorded with zero usage), so a retry storm can overshoot `tokens` and `cost`,
   and a reply interrupted partway can raise the zero-usage warning once on an
   endpoint that does report usage; the way up is for core to record an estimate
   for them, or for the reply the hook sees to say it was cut short.
5. The TUI exits 0 after a budget stop, on purpose, because the person watched the
   stop note and an interactive session is not a script that needs the code.
6. A hook fault turns the plugin off for the rest of the session (said on stderr by
   `servo run` and as a note in the TUI), and `predictive_stopping` can only
   see a request's input, never its reply, so one reply can overshoot a cap.
7. A fork's copied prefix is not counted against the fork, so forking a session at
   its cap starts a fresh budget: the cap is per session, not per lineage.
8. A resumed session that has history but no log at
   `<servo home>/sessions/<id>/events.jsonl` seeds zero, which the CLI cannot reach
   because the store opens the session from that same file; a host that keeps
   sessions elsewhere or names no servo home gets no cap across a resume.
9. Auto-title requests have no record of their own, so they are not counted; a title
   is one short request to the summarizer model per new session, and the way up is
   for the titler to record its usage.
10. The cost of a reply follows the cache counts it reports (`S468`).
    `Usage.input_tokens` is the whole prompt, and `cached_tokens` and
    `cache_write_tokens` are parts of it (`F102`), charged at the cache read and write
    rates (the input rate where the price has none). A provider that reports neither
    is therefore priced in full at the input rate however much its cache hit, so
    `cost` overstates it, and `tokens` counts cached tokens like any other. The estimate
    behind `predictive_stopping` cannot know whether the next request will hit, so it
    prices all of its input at the input rate of its tier and can refuse a request that
    would have fit; turning `predictive_stopping` off is the way round it.
11. The input estimate behind `predictive_stopping` counts the system prompt, messages,
    and tools, not the bytes of an attached image or PDF (`F14`), which travel beside
    the messages as `ModelRequest.media`, so a request carrying a large file is
    estimated low and can cross `tokens` or `cost` unrefused; the provider's count
    for it is recorded afterwards. The way up is to add the media bytes to the estimate.
12. A context tier applies only to a price the catalog supplies (`F118`/`S447`). An
    explicit `pricing` is flat, replaces the catalog's price entirely, and loses its
    tiers, so a model priced in config is charged the base rate on a request past a tier
    boundary. The way up is a way to state tiers in config.
13. Prices are those in force when a report or a cap is worked out, not when a session
    was charged: `servo usage` and a resumed or reloaded session's totals reprice stored
    usage at the prices of now. An inferred price follows the catalog cache, so a
    refresh that changes a model's price reprices past usage in later reports. The way
    up is to record the price on each reply.
14. A provider named like a catalog provider but pointed at another endpoint (a proxy
    or gateway with its own rates) is priced at the catalog's rates for that name, and a
    model id every catalog provider that lists it agrees on is priced under any provider
    name, unless one of them lists it without a usable price. Stating `pricing`, even
    zeros, overrides it.
15. Inferred prices make a cost cap bind for models that were unpriced before: a model
    with no `pricing` once added nothing to `cost` and earned one warning, and now adds
    what the catalog says it costs, so a `cost` limit written for the old behavior stops
    a session sooner. A model the catalog does not list still adds nothing, and a missing
    or unreadable cache (a first session, an offline machine, the fetch turned off) leaves
    it unpriced until a session reads one, so whether a cap counts a model can differ
    between sessions.

## Revisit When

- The log grows large enough that the first read is slow, which asks for a read off
  the runtime thread or a running total kept beside the log.
- Child sessions (a summarizer, subagents) must count against their parent, which
  asks for a roll-up the per-session log does not give.
- Usage reports reasoning or audio tokens apart from input and output, which asks for the rates the catalog already carries and the cost math ignores today (see [ADR-0031](0031-price-from-config-then-catalog-and-price-the-cache.md)).

## Related

[ADR-0003](0003-fixed-loop-drivable-sessions.md) · [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0024](0024-publish-the-skills-plugin.md) · [ADR-0026](0026-publish-the-mcp-plugin.md) · [ADR-0028](0028-worktree-plugin.md) · [ADR-0031](0031-price-from-config-then-catalog-and-price-the-cache.md) · [Tech spec: Config](../tech/config.md) · [Tech spec: Plugin system](../tech/plugin-system.md) · [Tech spec: Sessions](../tech/sessions.md) · [Roadmap: F12](../ROADMAP.md)
