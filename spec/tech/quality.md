---
type: Technical Spec
title: Quality gates
description: Performance targets, failure modes and recovery, security posture, testing strategy, and rollout with observability.
tags: [spec, tech, testing, security]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# Quality gates

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0007](../adr/0007-sandbox-as-pluggable-executor.md)

What the build promises, how it is measured, and what happens when a component fails. A target here is a budget: a change that regresses one is reverted or justified in the commit message.

## Performance Targets

| Metric | Target | Measured by |
|---|---|---|
| TUI cold start to first frame | ≤150ms p95 | `scripts/tui-bench.py` over an idle session |
| Bash call overhead (fresh `true`, excluding model) | ≤20ms p95 | criterion bench through the shell manager |
| Persistent-shell call overhead | ≤5ms p95 | criterion bench |
| Hosted command round-trip (`hello` via shim) | ≤15ms p95 | `hyperfine` in a session shell |
| Keypress to render | ≤16ms | the harness's write to the frame line's `at_unix_us` |
| Delta arrival to render | ≤50ms p95 | the frame line's `since_delta_us` |
| Resume of a 1k-event session | ≤300ms p95 | criterion bench on a generated log |
| Idle RSS (TUI, no session activity) | ≤50MB | `ps` sampling in `scripts/tui-bench.py` |
| `servo session ls` with 1k sessions | ≤200ms p95 | criterion bench |

Measured on macOS against a release build with `python3 scripts/tui-bench.py --runs 5` in a
120x40 pty: cold start to first frame 16ms median and 36ms worst, keypress to render 0.4ms, idle
resident set 7MB. The harness answers the primary device attributes query itself, because the
surface asks which terminal it is talking to before it draws and waits two seconds when nothing
replies: a pty that stays silent is a terminal nobody has, and its silence would otherwise be
counted as cold start. Both are read from a frame's own `at_unix_us` stamp — cold start against the
harness's spawn time and a keystroke against the harness's write — so the wait between the write and
the loop reading the key is in the keystroke, and nothing the harness did after the frame landed is
in either. The trace holds only lines written under the `servo_agent_tui` target, so another crate logging
at debug is not a frame. Delta arrival to render is instrumented but needs a provider stream, so the
harness does not cover it.

The CLI reports the model-facing prompt budget (base prompt ≤100 tokens) through
`servo session inspect --system-prompt --json`. It warns when the total exceeds
`budgets.system_prompt_warn_limit` (default `4000`) without trimming context.
Wiring the base budget into `task verify` is separate work.

## Failure Modes

| Failure | Detection | Behavior | Recovery |
|---|---|---|---|
| Model endpoint errors/rate limits | HTTP status, connect error | Retry with backoff (Providers). The UI shows the attempt and delay. | After 6 attempts: `model.error`, turn ends with an error, input preserved |
| Mid-stream disconnect | Stream error | The text that arrived is committed as `model.response`, then the turn ends with an error | Rerun the task |
| Malformed tool call | JSON parse, schema, or a required value that is blank | Tool result `invalid arguments: …`, never a started call | The model retries itself |
| Command hangs | `timeout` | SIGINT, 2s, SIGKILL on the process group | Persistent shell reset and the model told (A3) |
| Backgrounded child holds pipes | The bash process exited but pipes are still open | Drain for 100ms, then return | The child keeps running. The model is advised to use `job`. |
| Huge or binary output | Size or byte classification | Truncate or replace, save the full output | Model reads the file if needed |
| Process crash / `kill -9` | Next open: partial line, unfinished turn | Take the lock alone and reconcile `run/` first, then persist the truncation offset, tail length and running total, truncate, synthesize interrupted results, and warn about the dropped bytes | `servo run --resume`, or `servo session resume` in the frontend |
| Corrupt log on resume | A complete record that does not parse | `run/` is reconciled before the log is read, so the command a killed process left running is stopped even though the resume then fails and reports the corruption | Repair or move the session directory |
| A verdict that cannot be stored | `reaped` cannot be written | The pass stops where it is, the records not yet reached are left on disk, one warning says so, and the interrupted outcome is reported as unknown | Free space and resume again |
| Concurrent open of a session | `flock` fails | `SessionLocked{pid}` error, exit 2 | User closes the other process or resumes another session |
| Disk full on append | `ENOSPC` | Session stops before the next model request. The failure is reported on stderr, not in a log that cannot be written. | User frees space and retries the turn |
| Plugin hook error/panic/timeout | Result, `catch_unwind`, timer | That plugin's hooks are disabled for the session, with one `plugin.error` | Fix the plugin. Other plugins are unaffected. |
| Plugin startup failure | `register` returns Err | Servo refuses to start and names the plugin | Disable it in config |
| Duplicate command name | Registry insert | Startup error naming both plugins | Disable or rename one |
| Command named `servo` | Registry validation | Startup error naming the plugin, because the shim would shadow the harness | Rename the command |
| Prompt over warn limit | Estimate > `budgets.system_prompt_warn_limit` (default 4000) | Warning listing top contributors. Session proceeds. | Trim plugins or raise the limit |
| Socket token misuse | Token mismatch | Request rejected, warning logged | — |
| OTLP exporter down | Exporter error, timeout, or redirect | One bounded warning for the process, export stops, and the session continues (`F16`). A stalled export never blocks observation; a full queue drops spans. | — |
| Local log cannot be written | Directory, lock, open, write, rotate, or prune failure | One fixed warning for the process (`logging.file`), the file sink latches off, and the session, turn, or tool continues (`F104`). The warning never triggers another log write attempt. | Free space or fix the log path and restart |
| Runaway model loop | — | No automatic cap, by design | Ctrl-C; limits arrive with the budgeting plugin (`F12`, planned). |

## Security

- **Execution:** `none` executes model-chosen commands with the user's permissions. This risk is documented here and in the README. The seatbelt executor becomes the default on macOS once shipped.
- **Prompt injection:** repository content can steer the model. With `none` the mitigation is human oversight, not containment. The planned sandbox limits writes and network access independently of approval prompts.
- **Agent command guardrail:** every command the bash tool spawns gets `SERVO_BASH=1` after the strip list is applied. When it is set, the CLI hides and refuses interfaces meant for a person — bare `servo`, `servo session resume`, and every `servo secret` command including its help — before reading configuration, the keychain, or starting a surface. It is an implicit guardrail, not containment: a command can unset the variable, and an executor/sandbox (plus OS keychain access controls) is what makes a boundary.
- **Secrets:**
  - The removable `secrets` plugin stores keys in the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service on Linux) through accounts prefixed `servo-agent/`; a names-and-last-updated index (never values) is user-scoped at `~/.servo/secrets-index.json`, mode 0600, independent of `SERVO_HOME`; a legacy names-only array still reads as unrecorded times. Provider keys resolve from the environment or the keychain; `api_key_secret` is user-only config and defaults to `provider/<name>`, and `SERVO_API_KEY_ENV` overrides either source for the resolved provider. A keychain lookup failure at startup fails clearly; a redaction lookup failure degrades to pattern-only detection instead of failing the turn.
  - Values never appear in config, session logs, diagnostics, error messages, help output, JSON listings, or rendered hints. `SecretValue` has no `Display`/`Serialize` and redacts `Debug`; commands receive keys only through the provider encoder.
  - Keys are stripped from the bash env. Request records store a recipe and body fingerprint, not authorization headers. Config loading rejects an `api_key` field with a hint to use `api_key_env` or `api_key_secret`.
  - Redaction is a host boundary backed by the contributed `Redactor` and `SecretStore`, plus the `secrets` plugin's hooks at `SessionStart`, `UserMessage`, `ModelRequest`, and `ToolAfter`. The host applies it to prompts before storage or hashing; user input and tool metadata/errors before commit; model requests and streamed reply deltas before encoding or display; replies before persistence and display; tool results regardless of hook cancellation; and the `task` and `system_prompt` recorded in a parent's `child.spawned{spec}`. It detects common token prefixes, bearer/basic auth, named credentials, URL userinfo, PEM private keys, and exact stored values of at least eight characters. It reports only a `[redacted]` marker and `[redacted N secret(s)]`, never the value, prefix, or surrounding line. Telemetry's independent credential sanitizer still applies to traces.
  - **Not covered:** `outputs/bash-*.txt` spill files and the live `tool.output` transient stream are not rewritten, and pattern matching cannot catch encoded or transformed copies of a secret. With `secrets.disabled: true` (or the plugin absent), keychain storage and retrieval, `servo secret`, the redactor and store contributions, and therefore both the hooks and the host redaction boundary are unavailable; the limitation and disabled behavior are documented above and in the README.
  - Project `.servo.json` files cannot set user-only keys (see Configuration), so a cloned repository cannot redirect the API key, telemetry, or local logging, weaken the sandbox, or disable plugins.
- **Dispatcher socket:**
  - The socket directory is 0700 and the socket is 0600. The 256-bit token is per session, compared in constant time, and lives only in the session's process env.
  - The directory has to be owned by the user and closed to group and other, which matters under the `/tmp` fallback: a directory anyone else can write to could have the socket swapped out from under a shim. A directory that fails the check refuses the start instead of using it.
  - The socket does not outlive the attempt that bound it: a start that fails while installing shims unlinks it, so the next start does not find a socket nobody serves.
  - A failed `accept` is retried, not fatal. One descriptor shortage must not leave every shim in the session connecting to a socket with no reader.
  - Any process the session spawns can call hosted commands. That is the design.
- **Local diagnostic log:** off only when `logging.level` or `SERVO_LOG_LEVEL` is `off`; otherwise one `servo.log` under `<servo_home>/logs` (directory `0700`, file `0600`) is shared by every session in the process, including children. It observes the same committed-event and hook boundaries as F16 and shares F16's redaction policy; no raw event JSON is serialized. By default a line holds only structural metadata (identifiers, names, provider/model/API labels, usage, finish reasons, durations, exit codes, signals, hook point/plugin/outcome, enums, and error class/status); `logging.include_content = true` adds only F16's content allowlist, sanitized through the shared redactor. Credentials, endpoint URLs, headers, environment values, and config internals are never written even with content enabled, and transient deltas and tool output chunks are never logged. Records are single-line UTF-8 with an RFC 3339 UTC millisecond timestamp, uppercase level, record name, and `key=value` fields with control characters escaped; no ANSI. Rotation runs under an advisory file lock on the last-write local date, renames the active file to `servo.log.YYYY-MM-DD` (appending into an existing same-date archive), and prunes to the active file plus six newest archives. A logging failure latches only the local sink and reports the one `logging.file` warning, which only a visible session may claim and normal process shutdown prints once if unclaimed. The read-only status helper reports active path, current size, and next local-midnight rotation for the deferred `servo doctor` surface (`S376`, `F90`).
- **Tracing export:** off by default and sends spans only to a configured OTLP collector, never following an HTTP redirect to another destination. Each session's reloaded telemetry config decides its opt-in and content permission while sharing the process's one exporter, queue, and latch. By default spans carry structural metadata only: identifiers, names, provider/model/API labels, usage, finish reasons, durations, exit codes, signals, hook point/plugin/outcome, enums, and error class/status. `telemetry.otlp.include_content = true` adds an allowlist of interaction content from canonical events and hook boundaries (user and assistant message and reasoning text, tool arguments/descriptions/commands/outputs, command argv, hook reasons, error/warning text). Free-form content is sanitized against the session's configured endpoints, header values, and resolved keys, and against URL and credential patterns, before it becomes a span attribute or event. Credentials, auth headers, environment variables, endpoint URLs, and config redaction internals are never span attributes, events, logs, resource attributes, or warning text, even with content enabled. Export failures produce one fixed warning and no endpoint or error detail; only a session with a visible log may claim that warning, with normal process shutdown reporting any unclaimed warning to stderr, and the exporter runs on its own bounded queue and worker, never as a durable event sink.
- **Plugins:**
  - Compiled-in plugins are trusted code.
  - The planned external plugin host trusts plugins listed in global config.
  - Project-level config cannot define provider endpoints or capabilities, change the sandbox, telemetry, logging, or `experimental`, or define any plugin/built-in top-level entry (except TUI presentation preferences). Letting it register commands or external plugins requires trusting the directory once.

## Testing Strategy

- **Unit:** the fold, the truncation, sentinel parsing, retry policy, prompt builder sizes, config validation, and the registry conflict rules.
- **Planned property coverage:**
  - Any event sequence cut at any byte and then recovered yields a valid snapshot where every tool call has exactly one result.
  - `encode` is deterministic.
- **Integration, in-process against `servo-agent-testkit`:**
  - Scripted providers drive real sessions in temp workspaces, with a fake executor where process behavior is not needed.
  - Target: every non-human acceptance criterion whose behavior is not process-level.
- **End-to-end, against the `servo-agent-e2e` mock server:**
  - Only where process behavior is the thing under test: signals and interrupt, kill and resume, sandboxing, the dispatcher socket and shims (including the `hello` extensibility test), a plugin command starting a child session and reading its answer, HTTP retry (scripted 429/500/disconnect), a surface's rendering, and the secrets plugin's provider override, redaction, disabled-plugin, and unconfigured-key behavior with a fixture keychain backend.
  - Tests never open the developer's real OS keychain: CLI unit tests replace the secrets plugin with its in-memory fixture backend, the secrets plugin's own tests inject memory or failing backends, and `servo-fixture` always installs the file-backed fixture backend.
  - The mock server replays **scenario files** (YAML): ordered steps that assert on the incoming request (message count, last tool result regex, tool schema, and a regex over the whole body, so the wire's `stream` field and similar are pinned) and reply with scripted deltas, tool calls, or HTTP errors, as whole messages or as SSE events (`--no-stream` pins the first kind).
  - A scenario that sends a signal says what its countdown starts from. Interrupts start counting at the first request rather than at spawn, because a signal delivered before the frontend installs its handler kills the process with the default disposition, which would make the test a race instead of a proof.
  - Tests run the real `servo` binary with real bash.
- **Kill-and-resume test:** a scenario issues `sleep 30`. The test `kill -9`s the process mid-call, then runs `servo run --resume <follow-up>` headless and asserts the history and pairing. The same kill is used to check that the leftover command is stopped before anything that can fail: with the config broken, with the task empty, and with the log corrupted so the resume fails outright, the command is stopped first and the scenario watches a file the command writes to prove nothing is still writing after every Servo process has exited.
- **Protocol validation:** representative `servo_agent_sdk::protocol` types round-trip through JSON. A full scenario over an in-process JSON-RPC transport is planned.
- **TUI:** ratatui `TestBackend` snapshot tests (`insta`) for the key screens, plus unit tests for the state machine's rules and for what the surface routes: the `/name args` split, the alias a name resolves through, `/help` never drifting from the registered list, and a picker answer counted from one. Interrupt is tested through the handle.
- **TUI under a pty:** the surface is the one thing that only works under a real terminal, so `testing/e2e/tests/tui.rs` runs the real binary behind a pty and asserts on what a person would read. Terminal output carries frame *differences*, not screens, so `common/screen.rs` replays the cursor moves and erases onto a grid and the assertions are made against that grid. Covered there: a typed line reaching the model and the reply rendering, ctrl-c stopping a turn within two seconds, ctrl-c at an idle prompt leaving, a `/<name>` line running the command a plugin registered without the model hearing about it, and `/help` listing what the build has.
- **Benches:** the Performance Targets above, run with `task bench`. A change that regresses a target by more than 20% is reverted or justified in the commit message.
- **Evals (manual baseline):**
  - The Harbor installed-agent adapter installs the Linux musl `servo` binary in each task container and runs `servo run --no-stream --json -` with a writable `SERVO_HOME`. It parses `model.response` usage and `turn.finished` completions from `servo.jsonl`, captures stderr and the exit status in `servo.stderr` and `servo.exit_code` sidecar artifacts, and prices tokens from a fixed table: $2.00 per million input tokens, $0.10 per million cached input tokens, and $10.00 per million output tokens. `task benchmark` checks the runtime prerequisites, builds the musl binary, and runs the fixed subset.
  - Results go to one JSON report per run: pass, fail, or infrastructure error per task, tokens, cost, and wall time, with totals and an aggregate pass rate. Infrastructure errors are excluded from the pass rate and named in a note.
  - The task subset is 10 Terminal-Bench 2.0 tasks, sampled once with seed 62 from tasks with timeouts of at most 1800 seconds and stratified by difficulty. It was committed to `evals/benchmark/tasks.txt` before the first baseline and never changes after that; a new subset means a new file and a new baseline.
  - The harness and its unit tests are in `evals/benchmark`. The first live baseline (`S173`) and FreeHand parity (`F63`) are deferred, so `F62` provides the harness and fixed task subset without claiming benchmark results; that does not block the closed M2 gate.
- **Coverage:** line coverage over the unit and integration suite, measured with `cargo llvm-cov nextest` over the same suite as `task test:unit` and excluding `servo-agent-e2e` by package (`--exclude servo-agent-e2e`, not nextest's `-E` test filter, which still builds its `servo-fixture` binary under instrumentation), so the number describes the tests the gate already runs rather than a second suite. The end-to-end suite is out: it drives separate binaries built with a different feature set, and counting it would report on code the run never exercises.
  - **Floors are per crate**, because a workspace percentage lets a crate lose half its tests behind another crate's growth. `servo-agent-core` holds 95% and every other crate 85%, compared as integers (`covered * 100 >= floor * total`) so 84.995% fails an 85% floor. A crate with no executable lines is skipped rather than divided by zero.
  - **The suite runs once.** The coverage measurement *is* the test job: it runs the same package selection the unit suite always has, under instrumentation, and enforces the floors from that run. A second, uninstrumented test job would build the workspace twice to execute the same assertions.
  - **The report stays in the repository.** The job writes the table to the run summary and publishes the lcov and HTML report as an artifact for 14 days. No third-party service sees the code, and no token has to be kept.
  - **A red suite still reports.** The run leaves profile data rather than a report, so the report is written from that data after it: a failing test produces the table and the artifact exactly when the numbers are how the failure gets read.
  - **Test-only crates are measured, not gated.** `servo-agent-fixture-plugin` exists to be installed by tests, so its lines are mostly the fakes its own tests must declare and a floor there would grade the scaffolding. It stays in the table so a drop is visible, and its real behaviour is the end-to-end suite's. It is the only crate reported without a floor.
  - **The failure names the gap.** A crate under its floor reports how many covered lines it still needs, so the fix is a number rather than a review. `task coverage` reproduces the gate locally; `coverage:run` executes the suite, `coverage:report` merges what it left behind, and `coverage:collect` does both.
- **Verification gate:** the gate is `task verify`: `fmt:check`, `clippy -D warnings`, `nextest` plus doctests (the doctest step searches for a fenced block in a doc comment first and only builds the rustdoc harnesses when one exists), `cargo deny`, and `task deps:rule`. It runs in CI (`.github/workflows/ci.yml`) on every PR as parallel jobs on Ubuntu — formatting and the non-compiling audits, clippy, the unit suite under coverage with the per-crate floors and doctests, and the end-to-end suite — and the `Verification gate` job requires all of them, so it is green only when every gate ran and passed. Every job that runs as a PR check has a 10 minute hard cap (`timeout-minutes`) and an 8 minute soft cap reported from the run's job durations; a job that crosses the soft cap is optimized, parallelized, or sharded rather than given a longer timeout. Locally the rule is the minimum the change needs: `task verify:changed` maps the diff to the crates it touches plus their dependents and runs formatting, clippy, and `nextest` for that set, adding the end-to-end suite when the binary or the suite changed. The full `task verify` is for build and gate inputs (any workspace manifest, `Cargo.lock`, `rust-toolchain.toml`, `Taskfile.yml`, `scripts/`, `.github/`) and for reproducing CI; `task build:musl` still runs before tagging. Spec-only changes run `task spec:validate` and no Rust gate.

## Rollout and Observability

- **Distribution:** published to crates.io, so `cargo install servo-agent` installs the `servo` binary with the default-on TUI feature, plus planned GitHub Release binaries for macOS (arm64, x86_64) and Linux musl (x86_64, aarch64). The Linux binaries use `task build:musl`; attach verified builds to a tag manually.
- **crates.io publishing:** `.github/workflows/release.yml` runs when a GitHub Release is published. The tag supplies the crate version: `v<major>.<minor>.<patch>` for a final release and `v<major>.<minor>.<patch>-rc.<n>` for a prerelease, whose GitHub prerelease flag must be set; `scripts/set-release-version.py` validates that pairing and rewrites the workspace version, internal dependency constraints, and `Cargo.lock` before publishing. The job runs in a protected `release` environment with `contents: read` and `id-token: write`, exchanges GitHub OIDC for a short-lived crates.io token with `rust-lang/crates-io-auth-action@v1`, and stores no crates.io secret. `scripts/publish-crates.sh` publishes `servo-agent-sdk`, `servo-agent-core`, `servo-agent-tui`, `servo-agent-plugin-secrets`, then `servo-agent`; it skips versions already in the sparse index, waits for each new version to appear before publishing its dependents, and fails clearly on timeout. Only the five published crates named in [ADR-0013](../adr/0013-publish-the-secrets-plugin.md) carry `publish = true`; the test-only `servo-agent-fixture-plugin` and `servo-agent-testkit` stay unpublished, and the fixture binary lives in the unpublished `servo-agent-e2e` crate. Because Trusted Publishing requires each crate to exist, the `0.1.0` bootstrap is manual with a temporary token, followed by configuring the `release` GitHub environment and each crate's Trusted Publisher (owner `brandonburrus`, repository `servo`, workflow `release.yml`, environment `release`) and revoking that token. See [ADR-0012](../adr/0012-publish-releases-with-oidc.md) and [ADR-0013](../adr/0013-publish-the-secrets-plugin.md).
- **Versioning:**
  - semver.
  - The event schema carries `schema_version` in `session.created`. Readers handle older versions, and only additive changes are allowed within a major version.
- **Tracing:**
  - Spans: `servo.session`, `servo.turn`, `gen_ai.chat`, `servo.tool.bash`, `servo.command`, and `servo.hook`, correlated by session, turn, request, call, and invocation identifiers. `servo.hook` parents under the deepest active span; `servo.command` parents under the active tool span when its `call_id` matches, and otherwise under the session/turn. The `gen_ai.chat` span carries the GenAI semantic conventions: `gen_ai.system`, `gen_ai.request.model`, `gen_ai.usage.input_tokens`/`output_tokens`, and `gen_ai.response.finish_reasons` as a string array, omitting unavailable fields. A user message's text attaches to the turn span that follows it. A failed model attempt keeps its span through its retry notification or partial response, so a retried attempt ends when its retry is recorded and streamed partial text stays attached to the failed call. A `tool.finished` with no matching start during an active turn still gets a terminal error tool span, while unmatched resume-repair records stay outside the new trace. A command span remains open past its turn's finish until `command.finished`, draining only when the session ends. Failed calls, tools without an exit code or with a non-zero exit code, command failures, vetoes/timeouts, hook faults, and failed or interrupted operations carry an `ERROR` status or bounded outcome attribute, not content.
  - One OTLP exporter, queue, and failure latch are shared by every session in a process, including manager and child sessions, over OTLP/gRPC or OTLP/HTTP; HTTP redirects are not followed. `Session::end` awaits a bounded asynchronous flush that covers an export in flight so a delayed failure can still reach the session before its sink is released, without shutting the shared provider down; a close before the first turn leaves its trace open. Normal process exit attempts a bounded final flush and reports any unclaimed warning to stderr. An abrupt exit may lose queued spans but never blocks or fails the process.
  - The TUI's local frame trace writes to the file `SERVO_TUI_TRACE` names and writes nothing when the variable is unset; it is independent of OTLP export and the local diagnostic log.
  - The local diagnostic log (`<servo_home>/logs/servo.log`) is independent of OTLP opt-in: it writes whenever its level is not `off`, rotates on the local calendar date, and keeps the active file plus six dated archives. Its writer and failure latch are shared across sessions; a failure never fails a turn.
- **Personal SLO:** none formal. The success metrics in the PRD are the health signals.
