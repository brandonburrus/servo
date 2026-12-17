---
type: Architecture Decision Record
title: "ADR-0015: macOS containment uses the macos executor, narrowable project policy, and a loopback egress broker"
description: The macOS sandbox executor id, platform defaults, network policy grammar, project narrowing rules, broker credentials, denial audit, status surfaces, and hosted-boundary limits.
tags: [spec, adr, sandbox]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-14T00:00:00Z" }
---

# ADR-0015: macOS containment uses the `macos` executor, narrowable project policy, and a loopback egress broker

**Status**: Proposed
**Date**: 2026-12-14
**Deciders**: @brandonburrus

## Context

[ADR-0007](0007-sandbox-as-pluggable-executor.md) made process spawning a pluggable
`Executor`, with an OS-native sandbox planned as the default on macOS. Implementing
that in `F35` needed concrete answers ADR-0007 did not settle: the executor's id and
plugin, the default on platforms without a confined executor, the shape and
precedence of network policy, what a project layer may do to a user's sandbox, how
an allowlisted egress is enforced inside Seatbelt, how denials are audited without
recording payloads, and which surfaces report the posture.

Seatbelt can deny network access outright but cannot filter outbound destinations
to an allowlist. Giving the child raw network access so it could reach an allowlist
would make the allowlist advisory. A project repository also needs to be able to
tighten its own sandbox without being able to loosen the owner's.

## Decision

### Executor identity and defaults

The macOS executor is a compiled-in plugin, `servo-agent-plugin-sandbox` with
plugin id `sandbox` (the base sandbox plugin for later Linux and Windows
executors; not `seatbelt`, the name ADR-0007 used while the policy was a plan).
It registers an `ExecutorFactory` for executor id `macos`, so
`sandbox.mode = "macos"` selects it. The executor is available only on macOS when `/usr/bin/sandbox-exec`
exists; otherwise selection fails naming why it is unavailable.

A config that does not set `sandbox.mode` gets `macos` on macOS and `none`
elsewhere. Setting `sandbox.mode` to an id with no registered executor, or to an
unavailable executor, is a startup error. Executors are registry contributions:
the core registers `LocalExecutorFactory` for `none`, and a plugin may register
another. Duplicate executor ids are rejected at plugin load.

The Seatbelt profile denies by default, allows process operations, self-signals,
`sysctl-read`, `mach-lookup`, and file reads, denies reads and writes under
protected paths (`~/.ssh`, `~/.gnupg`, `~/.servo/config.json`,
`~/.servo/secrets.json`, `~/.servo/credentials.json`, `Library/Keychains`, and
`~/.servo/sessions`), and allows writes only to the workspace, the session's own
directory, the session temp directory, `/private/tmp`, and `/dev/null`/`/dev/tty`.
Network is allowed only as the selected network policy permits, plus outbound connections to the session's dispatcher Unix socket (`SERVO_SOCKET`) when it is set, which are not external network access.

### Network policy

`sandbox.network` is an object with `mode` (`off`, `allowlist`, or `open`; `deny`
is an alias for `off`), `allow`, and `deny`, each rule a host with an optional
port (`host`, `host:port`, `[ipv6]:port`; a leading `*.` matches strict
subdomains; an omitted port matches every port). Deny rules always beat allow rules.
The default is `mode = "off"` with empty lists. `open` grants the child the
executor's native network access with no broker.

In `allowlist` mode the executor starts a loopback HTTP/CONNECT proxy on
`127.0.0.1` with an ephemeral port and sets `HTTP_PROXY`, `HTTPS_PROXY`,
`ALL_PROXY`, and their lower-case forms to
`http://servo:<per-command-token>@127.0.0.1:<port>`, with `NO_PROXY` set to
loopback addresses. The broker mints a random credential per command, attributes
the credential to the command's `command_id`, requires it with a `407` otherwise,
enforces the same deny-before-allow policy on each destination, stops accepting
when the executor is dropped, and clears its credential table. The Seatbelt
profile permits outbound connections only to the broker's loopback port (and the
session's dispatcher Unix socket when present). The allowlist therefore covers
proxy-aware HTTP/HTTPS clients only; other network traffic fails closed.

### Project narrowing and trust

A project `.servo.json` may narrow the effective sandbox, never widen it. It may
replace `sandbox.mode = "none"` with a confined executor, but cannot remove an
executor or switch a confined executor to another one. The network mode rank is
`off < allowlist < open`; a project layer may lower it but not raise it. In
`allowlist` mode, every project allow rule must be matched by a user allow rule.
Project deny rules are appended to the user's deny list. Opening the network, or
setting a project sandbox block that would weaken the user's setting, is a config
error naming the file and the fix. The sandbox block is shape-checked in project
files like any other block.

### Denial audit and status

Network denials are recorded as metadata only: timestamp, optional session id,
optional `command_id`, destination host and port, and a reason. The broker appends
one JSON object per denial to `<servo_home>/logs/network-denials.jsonl` (mode
`0600`), and a session's broker also emits a `plugin.event` with plugin `sandbox`,
kind `network.denied`, and the same data. No request or response payload is written.

Posture is reported by `Executor::posture()` and exposed as `servo sandbox status
[--json]` (versioned JSON, `schema_version: 1`) and `/sandbox` in the TUI. The
report includes the selected executor, availability, sandboxed flag and summary,
effective network policy (including `effective_allow`), writable and protected
paths, the egress broker address when running, `hosted_boundary_outside_containment`,
and `escalation_grants` (zero until `F36`). Status surfaces are read-only and cannot
widen the policy. Hosted plugin commands run in the session process and therefore
outside containment; the status surfaces state that boundary explicitly.

## Alternatives Considered

### Native allowlist in the Seatbelt profile

- **Pros**: no broker, no proxy environment.
- **Cons**: Seatbelt filters addresses and ports, not hostnames, and cannot express
  an HTTPS hostname allowlist. A user-space proxy is needed for hostnames.
- **Why rejected**: would either expose raw network or not match configured rules.

### Transparent interception (pf or a network extension)

- **Pros**: works for non-proxy clients.
- **Cons**: requires root or a system extension and installation, which is far
  beyond a per-session executor.
- **Why rejected**: not self-contained; raw TCP stays closed instead.

### Treat project sandbox config as user-only

- **Pros**: simplest to state.
- **Cons**: a repository cannot ask for stronger containment than the user's
  default, which is a common useful request.
- **Why rejected**: narrowing is safe when checked as a partial order; widening
  stays user-only.

## Consequences

- **Easier**: adding Linux or Docker executors needs no core change beyond
  registering an `ExecutorFactory`; status surfaces read one posture type.
- **Harder**: allowlist enforcement only covers proxy-aware HTTP/HTTPS clients;
  raw TCP and DNS through the broker fail closed and must be documented. Seatbelt
  remains deprecated by Apple and may break in a future macOS.
- **Follow-ups**: escalation handling, denial-driven escalation, and `--approve`
  are `F36`; Linux containment is `F39`; a container executor is `F40`. `F35`
  ships posture and denial metadata, not grants.

## Revisit When

- Non-proxy clients need allowlisted egress.
- A project sandbox narrowing rule blocks a legitimate workflow.
- Apple removes or breaks `sandbox-exec` on a supported macOS.

## Related

[ADR-0007](0007-sandbox-as-pluggable-executor.md) · [ADR-0008](0008-reconcile-an-orphaned-command.md) · [ADR-0011](0011-config-shape-and-trust.md) · [Tech spec: Executors and sandboxing](../tech/executors.md#executors-and-sandboxing)
