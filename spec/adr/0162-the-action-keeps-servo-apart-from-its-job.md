---
type: Architecture Decision Record
title: "ADR-0162: The action keeps Servo apart from its job"
description: On a Linux runner the GitHub Action starts Servo in namespaces of its own, without root, the runner's files, or its processes. The action is published from a repository of its own that copies each release.
tags: [spec, adr, ci, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0162: The action keeps Servo apart from its job

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus

## Context

The first design of the [GitHub Action](../tech/github-action.md) counted everything that a job may do as the model's, because
GitHub's Linux runners let any program become root, and Servo has no sandbox there. A misled model could read the provider's
key and the job's token, and change what later steps run. The design also kept the action in Servo's own repository, where
GitHub's Marketplace cannot list it.

## Decision

1. **On Linux the action starts Servo in namespaces of its own.** It uses the runner's root once, to give root up: the command
   has no way to gain it, sees no process or socket of the runner, and leaves nothing outside the checkout. The rest of the job
   keeps `sudo` and Docker.
2. **It does not start Servo when it cannot do that**: as root, in a container job, or without `sudo`.
3. **Servo closes its own process on Linux**, wherever it runs, so that no program of the same user reads the key from it. It
   can also take a key from a file into its memory (`SERVO_API_KEY_FILE`), so that no program it starts inherits one.
4. **The network stays open**, and who may start a run is checked as before.
5. **The action is published from `getservo/servo-action`.** Its code and tests stay next to Servo. A workflow there copies each
   release under the same version, with no token that can write to another repository.

## Alternatives Considered

- **Remove the user's right to `sudo` for the rest of the job.** Later steps would lose it as well, and files that the command
  leaves for them would still be there.
- **A container.** Tools installed by earlier steps would be missing, which is what a task needs most.
- **Pass the key in a variable.** Servo starts Git and other programs with its own variables, and a command decides which program
  `git` is, or what Git's config starts.
- **A relay outside that adds the key.** Servo and the key would never meet, but several of a provider's settings follow from its
  address, and a command could still spend through the relay.
- **Wait for a Linux sandbox in Servo (`F39`).** The runner's root makes this possible now, with nothing installed. The sandbox can
  replace it later without a change for a workflow.
- **A key in Servo's repository that writes to the other one.** One more secret to lose, for a copy that can be made without it.

## Consequences

- A task that needs Docker or `sudo` has to do that part in a step before the action.
- A debugger can no longer attach to a running Servo on Linux without root, and it leaves no core dump.
- A release reaches the action within about an hour, not at once.

## Related

- [GitHub Action](../tech/github-action.md), [security](../SECURITY.md), `F156`, `F39`
