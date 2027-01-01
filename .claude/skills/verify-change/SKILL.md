---
name: verify-change
description: This skill should be used before committing or pushing in Servo, and whenever a check fails there. It applies when choosing which checks to run, when the user says "run the checks", "verify this", "finish verification", "CI failed", "CI timed out", or "is this test flaky", and when a build breaks with an rlib, rustix, or toolchain error. It should not be used for merge conflicts with main (use sync-main) or for a bug in Servo's own behavior.
---

## Purpose

Prove a change with the smallest set of local checks that can fail because of it, and leave the full gate to CI. The deliverable is quoted output of the checks that ran, plus the names of the ones left to CI.

## Rules

- **Never run the full `task verify`, `task test`, or a workspace-wide clippy or test run locally.** CI runs all of it on every pull request, and here it takes the machine from the other sessions building on it. This is the owner's rule.
- **Say what was left to CI** in the closing message. A partial gate reported as "all checks pass" is a false claim.
- **Never lengthen a timeout, add a retry, or ignore a test to get a green run.** `.config/nextest.toml` gives only `servo-agent-e2e` retries, on purpose.

## Workflow

### 1. Pick the checks

`task verify:changed` compares the branch and the working tree with `origin/main`, so fetch first. Add `-- --dry-run` to see its commands. After a dependency change, run `cargo check -p <crate>` first and commit the `Cargo.lock` it updates, because every check passes `--locked`. Run every row that matches:

| The change touches | Run |
|---|---|
| Rust code | `task verify:changed`: format, spec lint, clippy, and tests for the touched crates and their dependents. `protocol/`, `plugin-sdk/`, `sdk/`, `core/`, and `cli/` add `task invariants` |
| A manifest, `Cargo.lock`, `rust-toolchain.toml`, `Taskfile.yml`, `scripts/`, `.github/` | `task verify:changed`, which adds the audits and `task invariants` |
| Signals, resume, sandboxing, or what a terminal user sees | also `task test:e2e`, with a filter for the behavior: `task test:e2e -- -E 'test(resume)'` |
| The macOS sandbox | also `task test:native` |
| The Linux sandbox | also `task test:native:linux`, which needs bubblewrap |
| Wire types in `protocol/src/` | also `task schema:check` |
| A config key | `task docs:config`, then commit what it rewrote |
| `README.md`, or a crate's name, license, or description | `task readmes`, then commit what it rewrote |
| `spec/` | `task spec:check` |
| `docs/` | `task docs:check-current` (needs `npm ci` in `docs/` once per checkout) |
| New code in a crate | `task coverage` only when the crate may be near its floor: 95% for `servo-agent-core`, 85% for the rest |

### 2. Check what this Mac cannot see

CI lints on Linux. A helper that only `#[cfg(target_os = "macos")]` code uses is dead code there and passes here. Before pushing such a change:

```sh
cargo-zigbuild clippy --locked -p <crate> --all-targets --target x86_64-unknown-linux-musl -- -D warnings
```

### 3. Walk the change as a user

For a user-facing change, a green suite is not the evidence. Build the binary (`cargo build -p servo-agent --locked`) and run the command or screen with `target/debug/servo`. Use a scratch `SERVO_HOME`, so the run neither reads nor writes the owner's sessions and config.

### 4. When a check fails

1. Read the failure itself. For CI, `gh run view <run-id> --log-failed`.
2. Rerun that one test alone: `cargo nextest run -p <crate> -E 'test(<name>)'`, or for an end-to-end test `task test:e2e -- -E 'test(<name>)' --retries 0`. A pass on this Mac does not clear a failure on Linux.
3. If it fails alone, it is real: fix it.
4. If it passes alone, look at what it waits on before calling it load. The pty tests in `testing/e2e/tests/tui.rs`, `external_command` in core, and the sandbox egress tests are the ones known to lose races on a busy machine. An end-to-end test that failed on CI already failed three times in a row, so treat it as real or as a timing bug to fix, not as noise.
5. A CI job that times out is too slow, not unlucky. 8 minutes is the soft cap and 10 the hard one: optimize or split the job, never raise the limit. The jobs of `release.yml` that compile a binary have 15, and the nightly CodeQL scan 30.

## Gotchas

- **`cargo nextest run -p servo-agent-e2e` tests a stale binary.** It does not rebuild `servo` or `servo-fixture`. `task test:e2e` does.
- **"Required to be available in rlib format", or rustix errors, mean two Rusts wrote one `target/`.** Homebrew's `cargo` shadows rustup's. A `SessionStart` hook puts rustup's first; if `command -v cargo` is not `~/.cargo/bin/cargo`, run `export PATH="$HOME/.cargo/bin:$PATH"` in the same command.
- **Two builds in one checkout clobber each other.** Give a second agent its own worktree, or its own `CARGO_TARGET_DIR`.
- **A resumed worktree may rebuild from nothing.** A hook deletes `target/` from linked worktrees idle for 24 hours.
- **Plain `cargo test` breaks tests that change the working directory.** Use `cargo nextest run`.
