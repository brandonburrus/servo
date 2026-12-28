---
type: Architecture Decision Record
title: "ADR-0131: The owner can have updates installed without being asked"
description: An opt-in setting lets the terminal's daily look install the newest release in the background, and /update does the same on request, both from the terminal's own process and with the checks of servo update.
tags: [spec, adr, release, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0131: The owner can have updates installed without being asked

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus

## Context

`servo update` replaces the program when the owner runs it, and a terminal says once a day that there is a newer version. Installing
without being asked, and from inside a session, were out of scope. The owner asked for both: a setting that is off by default, and `/update`.

A new version is only as trustworthy as the GitHub account that publishes it ([what this trusts](../tech/distribution.md#what-this-trusts)).
With the setting on, nobody stands between a release and the machine.

## Decision

1. **`update.auto` is off by default and the owner's alone.** A project cannot set it.
2. **The daily look installs what it finds.** There is no service, no timer, and no second schedule. It runs in the terminal's process.
3. **Every check of `servo update` applies**, and only a stable release that is newer than the running one is installed.
4. **What another tool installed stays that tool's.** Cargo's and source builds are refused with what to run.
5. **Nothing that runs is restarted.** The terminal and its sessions go on with their version, and one line says to start `servo` again.
6. **`/update` runs in the terminal**, whose program it replaces, and never in a session's process. The model cannot reach either.

## Alternatives Considered

- **A background service that updates on a schedule.** It would update machines where no terminal is opened, and adds a service to install,
  watch, and remove for that.
- **Download now, replace at the next start.** The next start would do the work and could fail there. A replacement in one step is safe at any time.
- **Restart the terminal by itself.** It would lose what is on screen for a version the owner did not ask for at that moment.
- **Wait some days before installing.** It would give time to withdraw a bad release. The owner releases and uses Servo the same day.

## Consequences

- **A bad or stolen release reaches everyone who turned it on within about a day** of their next start.
- **An older version does not stay installed** while the setting is on.
- **A terminal that is killed in the middle can leave a file** beside the program. The next update removes it once it is an hour old.

## Revisit When

- Releases are signed with a key that GitHub does not hold.
- People other than the owner turn it on, which may call for a delay.

## Related

[ADR-0081](0081-release-binaries-built-in-ci.md) · [Distribution and updates](../tech/distribution.md#automatic-updates)
