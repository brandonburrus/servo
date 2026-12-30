---
type: Architecture Decision Record
title: "ADR-0015: macOS containment uses the macos executor, narrowable project policy, and a loopback egress broker"
description: The macOS sandbox executor id, platform defaults, network policy grammar, project narrowing rules, broker credentials, denial audit, status surfaces, and hosted-boundary limits.
tags: [spec, adr, sandbox]
status: stable
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-14T00:00:00Z" }
---

# ADR-0015: macOS containment uses the `macos` executor, narrowable project policy, and a loopback egress broker

**Status**: Accepted
**Date**: 2026-12-14
**Deciders**: @brandonburrus
**Amended by**: [ADR-0056](0056-subagents-are-background-jobs.md) · [ADR-0078](0078-a-command-reads-only-its-own-processes.md) · [ADR-0079](0079-a-session-writes-in-its-own-worktree.md) · [ADR-0080](0080-a-directory-that-became-a-link-is-refused.md) · [ADR-0087](0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md) · [ADR-0149](0149-commands-read-servos-files-and-use-the-network.md)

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

The Seatbelt profile denies by default, allows process operations, signals
targeted at the same sandbox, `sysctl-read`, a fixed `mach-lookup` allowlist, and
file reads. The Mach allowlist contains only the system services ordinary tools
need (logger, notifications, preferences, directory help and Open Directory
lookups); there is no broad `mach-lookup` allow, so pasteboard and keychain
services are refused there as well. A command reads the arguments, environment,
and details of only the processes it started
([ADR-0078](0078-a-command-reads-only-its-own-processes.md)). Protected paths are
split by root: the OS user home (`HOME`, falling back to the account home when unset or empty)
contributes `.ssh`, `.gnupg`, and `Library/Keychains`; the Servo home
(`SERVO_HOME`, defaulting to `~/.servo`) contributes `config.json`,
`keybinds.json`, `secrets.json`, `credentials.json`, `trust.json`, `sessions`,
`history`, `logs`, and `run`; the resolved user config file (`SERVO_CONFIG`,
otherwise `<servo_home>/config.json`) is protected wherever it points. The
shared names live in the SDK. Protected and write-denied paths are canonicalized
through their longest existing prefix and then appended lexically, so a path
that does not exist yet is still denied. `sandbox.read_deny` adds read denies
for credentials and shell history (a broad default list, replaceable by the
user; project layers may only append), and cannot remove a protected path. What
may not be read cannot be moved, linked, or cloned to another path either, and a
symbolic link that leads to it cannot be replaced.
The inherited command environment is filtered by `sandbox.env_allow` (exact
names or trailing-`*` prefixes) before Servo injects its own variables, and
`TMPDIR` points at the session's private `tmp/`.

Writable allows cover the workspace, linked-worktree git history where
permitted, the session's private `tmp/` scratch directory, a non-shared fallback
temp directory only when it overlaps nothing protected or writable, and only
`/dev/null` among devices (`/dev/tty` is not writable, so a sandboxed command
cannot reach the frontend terminal; `/dev/random` and `/dev/urandom` are
readable). Shared temporary directories such as `/private/tmp` are never
writable. The whole Servo home is write-denied except the session's `tmp/`
carve-out and, under [ADR-0079](0079-a-session-writes-in-its-own-worktree.md),
the session's own worktree, and the session's other entries stay write-denied and are never
grantable. Profile order emits broad writable allows, grant writes, `/dev/null`,
protected read/write denies, an own-session read allow, write-only subpath
denies, literal entry denies, scratch write allows, regex denies, read denies,
clone denies, and dispatcher socket denies. Subpath write-deny covers the own session's
host-owned state (`blobs`, `outputs`, `bin`, `run`, `plugins`, `meta.json`,
`meta.json.tmp`, `events.jsonl`, `events.jsonl.tmp`, `lock`, `dropped`,
`dropped.tmp`, `reaped`, `reaped.tmp`) and git metadata (`config`,
`config.worktree`, `hooks`, `commondir`) under the workspace's `.git` entries,
nested repositories and submodules, and a worktree's resolved `gitdir` and
`commondir` targets. The dispatcher socket is write-denied as a literal while an
outbound Unix socket connection to it is allowed; when it falls back to
`/tmp/servo-<uid>/`, that parent is write-denied too so it cannot be replaced.

A workspace that is a linked worktree keeps its git data outside itself, so its
writable allows also cover what a commit writes there: its own `gitdir`, and the
repository's `objects`, `refs`, `logs`, and `packed-refs` (with the lock and
temporary names git rewrites it through). The rest of the shared directory,
including the main checkout's index and `HEAD` and every other worktree's
directory, stays read-only, so `git gc` and `git worktree add` are refused. The
`.git` file is followed only when `gitdir` sits under `<commondir>/worktrees` and
its own `gitdir` file points back at this workspace; a pointer alone would let a
directory's contents choose what becomes writable. Regex denies cover every
worktree's `config`, `config.worktree`, `hooks`, `commondir`, and `gitdir`, in a
main checkout as well, and the `worktrees` directory and its entries cannot be
created, renamed, or removed: rewriting one would choose the hooks git runs
there, outside the sandbox. `.servo.json` is write-denied from the project root
to the workspace and anywhere beneath the workspace, and every granted root gets
the same `.git` and `.servo.json` denies. Literal entry denies include protected
paths, write-denied paths, own-session state entries, project config paths,
linked-worktree history, the workspace's parent, and their ancestors, so roots
and ancestors cannot be renamed, removed, or replaced even when they sit inside
a writable path. Regex denies cover nested and submodule `.git` entries and
their metadata. Host-side session and audit file opens use `O_NOFOLLOW` so these
paths cannot be swapped through a symlink planted in a writable location.
Network is allowed only as the selected network policy permits, plus outbound
connections to the session's dispatcher Unix socket (`SERVO_SOCKET`) when it is
set in every mode, including `open`; those connections are not external network
access.

### Network policy

`sandbox.network` is an object with `mode` (`off`, `allowlist`, or `open`; `deny`
is an alias for `off`), `allow`, and `deny`, each rule a host with an optional
port (`host`, `host:port`, `[ipv6]:port`; a leading `*.` matches strict
subdomains; an omitted port matches every port). Deny rules always beat allow rules,
and IPv4/IPv6 literals are canonicalized before comparison, treating
IPv4-mapped IPv6 addresses as IPv4. The default is `mode = "off"` with empty
lists. `open` grants the child direct IP network access in both directions with
no broker; combining `open` with non-empty `deny` rules is rejected by config
extraction and by executor/broker validation because open mode cannot enforce
the denials.

In `allowlist` mode the executor starts a loopback HTTP/CONNECT proxy on
`127.0.0.1` with an ephemeral port and sets `HTTP_PROXY`, `HTTPS_PROXY`,
`ALL_PROXY`, and their lower-case forms to
`http://servo:<per-command-token>@127.0.0.1:<port>`, replacing inherited values
and removing every case variant of `no_proxy`/`NO_PROXY`; it never sets
`NO_PROXY`, because a proxy bypass would escape the allowlist. The broker mints a
random credential per command, attributes the credential to the command's
`command_id`, and requires it with a `407` otherwise. It enforces deny-before-allow
on each destination, caps active handlers at 128 (returning `503` and closing
beyond the cap), caps headers at 32 KiB, and applies a 30-second handler I/O
timeout. Upstream connections share a 30-second dial deadline, dialled in short
slices that observe shutdown, and the accept loop retries transient accept errors
with bounded 20ms–500ms backoff while stopping on shutdown. `CONNECT` is refused
with `403` and audited whenever the policy has any non-IP-literal deny rule,
because a tunnel cannot inspect the hostname inside TLS. A destination refused
by the allow/deny rules is refused before resolution, so it is never looked up;
IP-literal deny rules are enforced against every resolved address of a permitted
destination before connecting. Plain HTTP accepts only
`http://` absolute-form, origin-form, or `*` targets with a valid `Host`, rejects
unsupported targets and malformed headers with `400`, validates the authority,
rewrites `Host` to the checked destination, strips hop-by-hop headers (including
`Connection`-listed tokens) and proxy headers, forwards `Content-Length` or
chunked bodies, rejects conflicting or unsupported framing, supports
`Expect: 100-continue` by sending the interim response before relaying the body
while rejecting other expectations with `417` and stripping `Expect` upstream,
and handles one request per client connection with `Connection: close` before
relaying the response body. Broker shutdown stops accepting, tracks and shuts
down active client/upstream streams, waits boundedly for handlers, and clears its
credential table and listener state; handler I/O timeouts are cleared around the
bidirectional stream copy. The Seatbelt profile permits outbound connections only
to the broker's loopback port (plus the session's dispatcher Unix socket when
present). The allowlist therefore covers proxy-aware HTTP/HTTPS clients only;
other network traffic fails closed.

### Project narrowing and trust

A project `.servo.json` may narrow the effective sandbox, never widen it. It may
replace `sandbox.mode = "none"` with a confined executor, but cannot remove an
executor or switch a confined executor to another one. The network mode rank is
`off < allowlist < open`; a project layer may lower it but not raise it. In
`allowlist` mode, every project allow rule must be matched by a user allow rule.
Project deny rules are appended to the user's deny list; appending a deny rule
when the user mode is `open` is also a config error because open mode cannot
enforce deny rules. Opening the network, or setting a project sandbox block that
would weaken the user's setting, is a config error naming the file and the fix.
The sandbox block is shape-checked in project files like any other block.
Projects may append `sandbox.read_deny` entries (user entries apply first) and
may set `sandbox.env_allow` only to a subset narrower than the user's allowlist.

### Denial audit and status

Network denials are recorded as metadata only: timestamp, optional session id,
optional `command_id`, destination host and port, and a reason. The plugin
redacts destination host, reason, and `command_id` through the session's
`TextRedactor` before either the session event or audit line is written. The
broker appends one JSON object per denial to the host-wide
`<servo_home>/logs/network-denials.jsonl` in a real `0700` directory, opening the
`0600` file with `O_NOFOLLOW`, and a session's broker also emits a `plugin.event`
with plugin `sandbox`, kind `network.denied`, and the same redacted data. A
failed audit append emits a redacted warning through `AuditSink::warning` (the CLI
commits a `warning` event with code `sandbox.audit`) or prints it to stderr when
there is no sink. No request or response payload is written.

Posture is reported by `Executor::posture()` and exposed as `servo sandbox status
[--json]` (versioned JSON, `schema_version: 1`) and `/sandbox` in the TUI. The
default `Executor::posture` reports the executor's id, summary, and sandboxed
flag, an `open` policy with empty rules, no broker, and a hosted boundary outside
containment exactly when the executor is sandboxed; `none` overrides it with the
workspace and `hosted_boundary_outside_containment: false`. `servo sandbox
status` asks `ExecutorFactory::posture` for a status-only posture so the macOS
factory reports availability and `egress_broker: "per-session loopback"` without
binding a listener or minting credentials; a running executor reports the actual
`127.0.0.1:<port>` address. The `none` executor reports its enforced `open` policy
with empty rules. The report includes the selected executor,
availability, sandboxed flag and summary, effective network policy (including
`effective_allow`), writable and protected paths, egress broker,
`hosted_boundary_outside_containment`, and `escalation_grants`. Status surfaces
are read-only and cannot widen the policy. Hosted plugin
commands run in the session process and therefore outside containment; the
status surfaces state that boundary explicitly.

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
  raw TCP and DNS through the broker fail closed, and hostname deny rules cannot
  be enforced through `CONNECT`, which is refused when any are configured. Seatbelt
  remains deprecated by Apple and may break in a future macOS.
- **Follow-ups**: escalation handling and `--approve` shipped in `F36` and are
  specified by [ADR-0018](0018-sandbox-escalation-in-the-tool-path.md); Linux
  containment is `F39`; a container executor is `F40`.

## Revisit When

- Non-proxy clients need allowlisted egress.
- A project sandbox narrowing rule blocks a legitimate workflow.
- Apple removes or breaks `sandbox-exec` on a supported macOS.

## Related

[ADR-0007](0007-sandbox-as-pluggable-executor.md) · [ADR-0008](0008-reconcile-an-orphaned-command.md) · [ADR-0011](0011-config-shape-and-trust.md) · [Tech spec: Executors and sandboxing](../tech/executors.md#executors-and-sandboxing)
