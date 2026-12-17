---
type: Technical Spec
title: Executors and sandboxing
description: The Executor seam, the default `none` and `macos` executors, network policy and deny audit, and the planned Linux and Docker sandboxes.
tags: [spec, tech, sandbox]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-14T00:00:00Z" }
---

# Executors and sandboxing

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0007](../adr/0007-sandbox-as-pluggable-executor.md), [ADR-0015](../adr/0015-macos-containment-policy-and-egress.md)

Sandboxing is the executor's job, not the tool's. A different sandbox is a different `Executor`; the loop and the model-facing surface do not change.

## Executors and sandboxing

An executor is the spawn primitive. The shell manager implements fresh, persistent, and job semantics on top of it, so the sandbox applies uniformly ([ADR-0007](../adr/0007-sandbox-as-pluggable-executor.md)).

```rust
pub trait Executor: Send + Sync {
    fn id(&self) -> &str;
    fn info(&self) -> ExecutorInfo;            // { sandboxed: bool, summary: String }
    fn posture(&self) -> SandboxPosture;       // what status surfaces report
    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>>;
    fn reap(&self, record: &Path) -> Result<Reaped>;            // default: Gone
}
#[async_trait]
pub trait ExecChild: Send {
    fn stdin(&mut self) -> Option<Box<dyn AsyncWrite + Send + Unpin>>;
    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin>;   // merged
    fn signal_group(&self, sig: Signal) -> Result<()>;
    fn guard(&self, path: &Path) -> Result<()>;                  // default: writes nothing
    async fn wait(&mut self) -> Result<ExitStatus>;
}
```

- `guard` and `reap` are the same fact from both ends: the record of a live command's process group, and what to do with one left behind. They live on the executor because the process group is the executor's, and an executor that cannot have children outlive it leaves both at their defaults, which cost nothing ([ADR-0008](../adr/0008-reconcile-an-orphaned-command.md)). `guard` creates the record owner-only (`0600`). `reap` decides from membership, not leader liveness: it lists the group's members, treats a group with no live member (a zombie runs nothing) as `Gone`, and returns `Unverified` without signalling when `ps` cannot answer within a second, when the recorded leader is no longer among the live members, or when the leader's start time falls outside the asymmetric window of 5s before to 1s after the record. A verified group is sent `SIGKILL`, and `Stopped` is reported only after membership is confirmed empty within a bounded wait that covers the wait as a whole rather than each `ps` call, so a stalled process table costs the resume about two seconds and no more; a group that survives the signal, and a group whose signal cannot be delivered, are `Unverified` and their records are kept. Its name is reserved first, by creating the file exclusively and skipping a taken name for the next ordinal, so a recycled pid can never write into a record an older group still owns; the record is then written as the first thing after `spawn` returns, before any output is read and before stdin is written, because until it exists a killed Servo has no way to find the group; that window cannot be closed without a supervisor process, so it is kept to a single write and nothing else. A record that cannot be written is fatal for the call: the child is signalled and waited on, and the call fails saying the command was launched and stopped but may already have had effects, rather than leaving it running unrecorded or telling a model to run it again. With no `run/` directory configured nothing is recorded and nothing fails. `ProcessExecutor` in the SDK implements this process-group machinery for other executors to wrap; a record written under one `sandbox.mode` is still reaped under another because the format and the process group are the same.

- `sandbox.mode` in config names the executor. Each mode is an executor with the same id, registered through `ExecutorFactory` in the registry: the core registers `LocalExecutorFactory` for `none`, and the `sandbox` plugin registers `MacosExecutorFactory` for `macos`. `sandbox.mode` is validated against registered executors after plugins load; an unknown id or an unavailable executor is a startup error naming the reason. Duplicate executor ids are rejected. Exactly one executor matches `sandbox.mode`.
  - `none`: no sandbox. `ProcessExecutor` with `process_group(0)` and `killpg` for signals. Default on platforms without a confined executor.
  - `macos` (default on macOS): `sandbox-exec` with a generated Seatbelt profile, available only when `/usr/bin/sandbox-exec` exists. See [macOS containment](#macos-containment).
  - `docker` (planned, `F40`): the loop stays on the host and bash runs in a container.
  - Linux containment (planned, `F39`): a separate executor plugin.
- **Posture** is reported through `Executor::posture() -> SandboxPosture`: executor id, availability, sandboxed flag and summary, workspace, writable and protected paths, effective `NetworkPolicy` (including `effective_allow`), `egress_broker`, `hosted_boundary_outside_containment`, and `escalation_grants` (zero until `F36`). A running executor sets `egress_broker` to its `127.0.0.1:<port>` address; a status-only posture reports `"per-session loopback"` when policy would start a broker without starting one. `ExecutorFactory::posture` defaults to creating the executor; factories that own runtime resources override it to answer status without starting them. `servo sandbox status [--json]` asks the factory and reports the enforced posture without starting a broker or minting credentials (falling back to configured policy when unavailable); `none` reports its enforced `open` policy with empty rules. The TUI `/sandbox` command renders posture read-only. See [surfaces](surfaces.md).
- **Hosted commands** run in the session process, outside the executor's containment; status surfaces state that boundary (`hosted_boundary_outside_containment: true`).
- **Escalation on denial** is planned in `F36`: a `tool_after` hook detects sandbox denials and asks the user, through the session's approval request API, to rerun that one command with a grant for the requested capability. In headless mode, approval follows `--approve never|always` (default `never`). Denials are only recorded as metadata in `F35`; no grant is issued.

## macOS containment

`servo-agent-plugin-sandbox` contributes plugin id `sandbox` and executor id `macos` ([ADR-0015](../adr/0015-macos-containment-policy-and-egress.md)). The profile is generated from the config and `ExecutorContext`:

- `(deny default)`; process operations, self-signals, `sysctl-read`, `mach-lookup`, and file reads are allowed.
- Protected paths are split by root: the OS user home (`HOME`) contributes existing `.ssh`, `.gnupg`, and `Library/Keychains`; the Servo home (`SERVO_HOME`, defaulting to `~/.servo`) contributes `config.json`, `secrets.json`, `credentials.json`, and `sessions`. Paths are canonicalized and deduplicated, and are denied for read and write.
- Writes are allowed to the workspace, the session's own directory, the session temp directory, `/private/tmp`, and `/dev/null`/`/dev/tty`; `/dev/random` and `/dev/urandom` are readable. Profile order applies broad writable allows, then protected read/write denies, then an own-session read/write allow, then write-only denies for `<session>/run` (command guard records) and `<servo_home>/logs` (audit file) so neither can be swapped through a writable path.
- The network policy is `sandbox.network`: `mode` is `off` (alias `deny`), `allowlist`, or `open`; `allow` and `deny` are host rules with an optional port (`host`, `host:port`, `[ipv6]:port`; leading `*.` matches strict subdomains). Deny beats allow. Default is `mode = "off"` with empty lists. `open` emits `(allow network*)` and no broker; a non-empty `deny` with `open` is rejected by both config extraction and the executor/broker. `off` emits no network allowance. `allowlist` permits outbound connections only to the loopback broker port. In every non-open mode, an outbound connection to the session's dispatcher Unix socket (`SERVO_SOCKET`) is permitted when it is set.
- In `allowlist` mode the executor starts a loopback HTTP/CONNECT proxy on an ephemeral `127.0.0.1` port and injects `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, their lower-case forms (`http://servo:<token>@127.0.0.1:<port>`), and `NO_PROXY=localhost,127.0.0.1,::1`. Each command gets a random credential, attributed to its `command_id`; a request without a valid credential gets `407`. The proxy enforces deny-before-allow per destination. `CONNECT` is refused with `403` and audited whenever the policy has hostname deny rules, because a tunnel cannot inspect the hostname inside TLS. Plain HTTP validates authority, rewrites `Host` to the checked destination, drops client `Host`/`Proxy-Authorization`/`Proxy-Connection`, and relays request and response bodies concurrently. Broker shutdown stops accepting, tracks active client/upstream streams, shuts them down, waits boundedly for handlers, and clears credentials and listener state. Only proxy-aware HTTP/HTTPS clients can use the allowlist; other network traffic fails closed.
- Network denials are recorded as metadata only: timestamp, optional session id, optional `command_id`, host, port, and reason. No payload is recorded. The destination host is redacted through the session's `TextRedactor` before either the session event or audit line is written (the CLI also redacts command id and reason in the event before commit). The broker appends a JSON line (`event: "sandbox.network.denied"`) to the host-wide `<servo_home>/logs/network-denials.jsonl`, creating the parent as a private `0700` directory, requiring the audit parent to be a real directory, opening the file `0600` with `O_NOFOLLOW`, and forcing `0600` permissions; it also emits `plugin.event` with plugin `sandbox`, kind `network.denied`, and fields `{ts_ms, session_id?, command_id?, host, port, reason}`. The audit path defaults to that file under `<servo_home>/logs/`.
