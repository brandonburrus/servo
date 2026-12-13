---
type: Technical Spec
title: Executors and sandboxing
description: The Executor seam, the pessimistic `none` executor, and the planned OS-native and Docker sandboxes.
tags: [spec, tech, sandbox]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:26:31Z" }
---

# Executors and sandboxing

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0007](../adr/0007-sandbox-as-pluggable-executor.md)

Sandboxing is the executor's job, not the tool's. A different sandbox is a different `Executor`; the loop and the model-facing surface do not change.

## Executors and sandboxing

An executor is the spawn primitive. The shell manager implements fresh, persistent, and job semantics on top of it, so the sandbox applies uniformly ([ADR-0007](../adr/0007-sandbox-as-pluggable-executor.md)).

```rust
pub trait Executor: Send + Sync {
    fn id(&self) -> &str;
    fn info(&self) -> ExecutorInfo;            // { sandboxed: bool, summary: String }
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

- `guard` and `reap` are the same fact from both ends: the record of a live command's process group, and what to do with one left behind. They live on the executor because the process group is the executor's, and an executor that cannot have children outlive it leaves both at their defaults, which cost nothing ([ADR-0008](../adr/0008-reconcile-an-orphaned-command.md)). `guard` creates the record owner-only (`0600`). `reap` decides from membership, not leader liveness: it lists the group's members, treats a group with no live member (a zombie runs nothing) as `Gone`, and returns `Unverified` without signalling when `ps` cannot answer within a second, when the recorded leader is no longer among the live members, or when the leader's start time falls outside the asymmetric window of 5s before to 1s after the record. A verified group is sent `SIGKILL`, and `Stopped` is reported only after membership is confirmed empty within a bounded wait that covers the wait as a whole rather than each `ps` call, so a stalled process table costs the resume about two seconds and no more; a group that survives the signal, and a group whose signal cannot be delivered, are `Unverified` and their records are kept. Its name is reserved first, by creating the file exclusively and skipping a taken name for the next ordinal, so a recycled pid can never write into a record an older group still owns; the record is then written as the first thing after `spawn` returns, before any output is read and before stdin is written, because until it exists a killed servo has no way to find the group; that window cannot be closed without a supervisor process, so it is kept to a single write and nothing else. A record that cannot be written is fatal for the call: the child is signalled and waited on, and the call fails saying the command was launched and stopped but may already have had effects, rather than leaving it running unrecorded or telling a model to run it again. With no `run/` directory configured nothing is recorded and nothing fails.

- `sandbox.mode` in config names the executor. Each mode is an executor with the same id:
  - `none` (the current default): no sandbox. `tokio::process::Command` with `process_group(0)` and `killpg` for signals.
  - `seatbelt` (planned): described below.
  - `docker` (planned): the loop stays on the host and bash runs in a container.
- The planned `seatbelt` plugin wraps spawns in `sandbox-exec` with a generated profile. The policy follows Codex's workspace-write model:
  - Writes are allowed to the workspace, `$TMPDIR`, and the session directory.
  - Reads are allowed everywhere except a deny list (`~/.ssh`, keychains, `~/.servo/config.json`).
  - Network is off.
  - Unix-socket connections are allowed only to `SERVO_SOCKET`.
- **Escalation on denial** is a `tool_after` hook. It detects sandbox denials and asks the user, through the session's approval request API, to rerun that one command with the `none` executor. In headless mode, approval follows `--approve never|always` (default `never`).
