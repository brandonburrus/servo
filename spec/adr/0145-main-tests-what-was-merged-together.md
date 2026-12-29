---
type: Architecture Decision Record
title: "ADR-0145: A pull request may merge without the newest main, and CodeQL runs at night"
description: The ruleset on main asks for neither an up-to-date branch nor CodeQL, main tests its newest commit in one run at a time, and a nightly workflow scans it.
tags: [spec, adr, ci, quality]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-29T00:00:00Z" }
---

# ADR-0145: A pull request may merge without the newest main, and CodeQL runs at night

**Status**: Accepted
**Date**: 2026-12-29
**Deciders**: @brandonburrus
**Amends**: [ADR-0091](0091-more-checks-are-required-on-main.md)

## Context

The owner found that everything moved too slowly. Over 70 pull request runs from 2026-12-27 to 2026-12-29, a push took
30 minutes at the median until every check was green. The Linux tests were done after 9. The rest was the wait for a Mac
and CodeQL, whose Rust scan took 16 minutes on every push.

The ruleset also required a branch to contain the newest `main`, so each merge made every other pull request run again.
The 59 pull requests merged in that time took 8.2 runs each on average, and 5.1 of those tested a merge commit.

## Decision

- The ruleset on `main` does not require a branch to be up to date. Green checks and no conflict are enough.
- CodeQL is not a required check. `.github/workflows/codeql.yml` scans `main` every night in place of GitHub's default setup.
- `main` has one CI run at a time. The commits that arrive during it are tested together, by one run of the newest.
- When a run on `main` fails, its fix goes before any other merge.
- A release's pull request still runs everything.

## Alternatives Considered

- **GitHub's merge queue** tests a combination before it merges. It works only in a repository that an organization owns.
- **Keeping the up-to-date rule and only moving CodeQL.** Each push would be faster, with as many of them.
- **Scanning each pull request without requiring it.** The scan would still take runners from the tests, and nobody waits
  for its answer.

## Consequences

- Two pull requests can pass apart and fail together. `main` shows it after the merge.
- A failure on `main` can come from any of the commits that its run tested.
- A security finding arrives up to a day after the merge, under the repository's code scanning alerts.
- Pull requests that do not depend on each other need no stack.

## Revisit When

- `main` breaks often enough that fixing it costs more than the runs that the rule caused.
- The repository moves to an organization, where a merge queue is possible.

## Related

[ADR-0050](0050-accepted-review-risks.md), [ADR-0091](0091-more-checks-are-required-on-main.md)
