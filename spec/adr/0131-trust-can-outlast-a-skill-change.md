---
type: Architecture Decision Record
title: "ADR-0131: Trust can outlast a changed skill"
description: The owner's config can keep a project trusted when only the files of its skills change. It is off by default, and config and agent definitions still ask again.
tags: [spec, adr, config, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0131: Trust can outlast a changed skill

**Status**: Accepted
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Amends**: [ADR-0105](0105-trust-covers-whole-skills.md)

## Context

[ADR-0105](0105-trust-covers-whole-skills.md) ends a project's trust when any file of its skills changes. In a
repository whose skills change most days, nearly every pull asks again. The owner was asked each time they opened the
project, and a question that always comes is answered without looking.

## Decision

- **`trust.keep_on_skill_change`**, a boolean in the user's config, `false` by default. With `true`, a project
  stays trusted when only files that its skills alone use change, are added, or go away.
- **`.servo.json` and agent definitions still ask**, also those inside a skill's folder.
- **A grant made with it on stores a digest without those files**, under a domain tag of its own. The format of
  the store does not change. Such a grant holds only while the setting is on.
- **It is read from the config file alone.** `-c` does not count, because a grant outlives the command, and a
  project cannot set it. A config that cannot be read counts as off.

## Alternatives Considered

- **On by default.** A pulled skill changes what the model is told to do, and only the owner can say that they
  trust everyone who writes to a repository.
- **Trust a project for good once granted.** Its config and its agents would change unnoticed too, and those say
  what starts on the host and under which rules.
- **Store both digests in each grant.** The older grant would then hold as soon as the setting is on, but a store with
  an unknown field is refused by every older Servo.

## Consequences

- **Risk**: with it on, a changed skill reaches the model without a question. The sandbox and the owner's command
  permissions still hold what the model then runs.
- A grant from before it was turned on is asked for once more, at the next change to a skill. So is every grant made
  under it once it is turned off, and by an older Servo, which knows neither the digest nor the setting.
- Trust for one run (`RunTrust`) stays with the exact content.

## Related

[Configuration](../tech/config.md) · [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) · [ADR-0117](0117-experimental-mirrors-the-config.md)
