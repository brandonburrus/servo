---
type: Architecture Decision Record
title: "ADR-0156: A paused session keeps Claude's cache for an hour"
description: Without a set lifetime, a large session at Anthropic asks for a one-hour cache from its first pause of more than five minutes on. Agents and short sessions stay at five.
tags: [spec, adr, core, providers]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0156: A paused session keeps Claude's cache for an hour

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus

## Context

Anthropic [keeps a cache entry](https://platform.claude.com/docs/en/build-with-claude/prompt-caching) for five minutes, or for an hour when asked.
Writing costs 1.25 times the input price or 2 times, and reading 0.05 to 0.1 times. Whoever thinks for six minutes about a reply pays
for the whole conversation again. The owner wanted an hour as the default where it makes sense.

The logs of one Mac, 56 sessions and 1,180 requests over three days, were priced under each rule, at the read price of Opus 5.6:

| Rule | Total cost | Agents | Sessions made dearer | Worst session |
|---|---|---|---|---|
| Always an hour | -22.8% | +46.6% | 47 | +60% |
| An hour from the first pause on, from 20,000 input tokens on | -20.4% | 0% | 4 | +29.7% |

Without the largest session, the second rule costs 1.3% more than five minutes throughout.

## Decision

1. **A session starts with the provider's five minutes.** The first request that comes more than five minutes after the one before it, in a conversation of at least 20,000
   input tokens, asks for an hour, and so does every later one. The cache is gone at that point, so the change itself loses none.
2. **`caching.ttl` wins** in both directions, `5m` included.
3. **An agent never switches.**
4. **Only at Anthropic's own address.** Whether a gateway passes the lifetime on, and what it charges, is not known.
5. **The log keeps the choice** in `model.request.cache_ttl`, where a resume and a fork find it and the bill reads the price.

## Alternatives Considered

- **An hour for every session that a person starts.** Short ones cost up to 60% more.
- **An hour for the conversation and five minutes for its end.** What is written for five minutes has to be written again to be kept for an hour.

## Consequences

- A long session with pauses is much cheaper. One that is paused in once and never again costs more, by 30% at worst in these logs.
- The evidence is thin: the logs cover three days, the whole saving comes from one long session, and its model was not Claude. The limit of 20,000 is a judgment.

## Related

- [Provider APIs](../tech/provider-apis.md#messages), [usage records](../tech/usage-records.md#one-hour-cache-writes), `F102`, `F210`
