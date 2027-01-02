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
| TUI cold start to first frame, in every kind of project below | ≤40ms p95 | `scripts/tui-bench.py --project KIND`, the first frame's `at_unix_us` |
| TUI cold start until a prompt can be sent, the same | ≤250ms p95 | the same run, the first frame that says `ready=true` |
| Bash call overhead (fresh `true`, excluding model) | ≤20ms p95 | `scripts/command-bench.py`, `bash` |
| Named-shell call overhead | ≤5ms p95 | criterion bench `shell/named` less `shell/clean` in `core/benches/shell.rs` ([measured](named-shells.md#performance-targets)) |
| Hosted command round-trip (`job list` via its shim, no jobs) | ≤15ms p95 | the same, `hosted` |
| Keypress to render | ≤16ms | the harness's write to the frame line's `at_unix_us` |
| Keypress to render, eight agents at work | ≤16ms | the same, with `scripts/tui-bench.py --agents 8` |
| Delta arrival to render | ≤50ms p95 | the frame line's `since_delta_us`, with `scripts/tui-bench.py --stream 400` |
| Resume of a 1k-event session | ≤300ms p95 | criterion bench `resume/1k_events` in `core/benches/resume.rs` (`S178`) |
| Idle RSS (TUI, no session activity) | ≤50MB | `ps` sampling in `scripts/tui-bench.py` |
| A piece of a reply, from the session to a client of its [connection](protocols.md#session-connection) | ≤2ms p95 | criterion bench `connection/piece` in `core/benches/connection.rs` |
| What [`servo rpc`](rpc.md#performance-targets) adds to that piece | ≤2ms p95 | criterion bench `connection/piece_passed_on` less `connection/piece`, the same file |
| Joining a 10,000-message session over its connection | ≤300ms p95 | criterion bench `connection/attach_10k_rows`, the same file |
| `servo session ls` with 1k sessions | ≤200ms p95 | criterion bench `sessions/1k_list` in `core/benches/sessions.rs` (`S178`) |
| First result of `servo session search` in 1 GB of logs, files in memory | ≤300ms | criterion bench `sessions/1gb_search_first`, the same file |
| All results of the same | ≤1s | criterion bench `sessions/1gb_search_all`, the same file |

The cold start was measured on a quiet macOS machine against a release build in a 120x40 pty, as
median / p95 in milliseconds:

| `scripts/tui-bench.py --project` | First frame | Ready for a prompt |
|---|---|---|
| `empty`, a directory with nothing in it | 20 / 36 | 62 / 88 |
| `large`, a repository of 5,000 directories and 70,000 files | 13 / 16 | 161 / 185 |
| `large --resume`, a session stored there | 24 / 27 | 133 / 154 |
| `worktree`, a linked worktree of such a repository | 17 / 28 | 264 / 289 |

The length of a session is measured with `--project empty --resume --messages N`. The surface draws [only its newest
messages](surfaces.md#a-long-session), so what length adds is the session reading its log. On a busy machine, ready for a
prompt was 59 / 101 at 100 messages, 72 / 86 at 1,000, and 222 / 348 at 10,000, whose p95 was over the target there.

A linked worktree trusted through its main checkout has two trees to walk
([ADR-0097](../adr/0097-draw-before-trust.md)) and is ready later than the target. That is a known
limit, which the owner accepted.

Keypress to render was 0.6ms at p95. An idle terminal and the process of its session take 51MB together, 1MB over
the target, with what the two share [counted twice](detached-sessions.md#performance-targets). The first start of a
version of Servo in a home takes about a second until ready, where later ones take under 0.1. It makes the
[copy of the program](detached-sessions.md#versions-and-updates) that sessions run from, and macOS likely checks
that new file as it first runs, which was not measured apart. The harness answers the primary device attributes query itself. The surface asks it after the first
frame and reads no key until the terminal answers, or for two seconds when nothing replies: a pty
that stays silent is a terminal nobody has, and its silence would otherwise be counted in the
keystroke. Cold start and keystroke are both read from a frame's own `at_unix_us` stamp, against the
harness's spawn time and the harness's write, so the wait between the write and the loop reading the
key is in the keystroke, and nothing the harness did after the frame landed is in either. The trace holds only lines written under the `servo_agent_tui` target, so another crate logging
at debug is not a frame.

### Commands and streamed replies

Measured on 2026-12-27 on an Apple M1 Pro with macOS 26.6, against a `dist` build, while other work ran
on the machine. Milliseconds, the higher p95 of two runs where there were two:

| Measure | Median | p95 | Target |
|---|---|---|---|
| Bash call of `true`, `macos` executor | 18 | 20 | 20 |
| Bash call of `true`, `none` executor | 4 | 6 | 20 |
| Hosted command `job list`, `macos` executor | 7 | 8 | 15 |
| Delta arrival to render | 23 | 34 | 50 |
| Piece sent to render | 24 | 35 | |

Starting `sandbox-exec` with its profile is most of a bash call under the `macos` executor, which has no
room left below its target.

`scripts/command-bench.py` runs one session of the real binary against an endpoint of its own. A bash
call is timed from its `tool.started` event to its `tool.finished`, so the executor is in it.
`core/benches/shell.rs` times the shell manager alone, without an executor's sandbox. A hosted command
is timed inside the session's shell, from starting its shim to the shim's exit.

`--stream` sends a reply at fifty pieces a second. The surface stamps an event when it reaches the
terminal's own process, and the session runs in another, so `since_delta_us` leaves out the way
between the two. The harness therefore also times each piece from its own write to the frame
(`piece_ms`), which has no target of its own.

The storage and stream criterion benches are in `task bench`. On a local macOS release build
(`cargo bench -p servo-agent-core --bench resume --locked`, `--bench stream`, and
`--bench sessions`) the 1k-event resume estimate was 2.8ms and the 1k-session listing estimate was
132ms (115–154ms), both inside their targets. `--bench connection` gave under 0.1ms at p95 for a piece of a reply and under
8ms for joining, both ends in one process. Three scenarios have no target and are there to
compare a change against the run before it: `resume/10k_rows` (55ms), which resumes a
10,000-message session of about 500 bytes a message the way the CLI wires one, with its event
fanout, edit policy, redaction, and published context; `stream/1k_deltas` (2.1ms), one turn
of a new session whose scripted provider streams 1,000 deltas; and `stream/turn_over_10k_rows`
(46ms), one turn over that 10,000-message session. These are local measurements, not CI
records.

### What grows with a session

Measured on 2026-12-28 on Linux with four cores, `dist` builds before and after reading and redacting were made faster.
Only search has a target; the two `servo usage` rows were measured later on a Mac, as noted below:

| Measure | Before | After |
|---|---|---|
| One step of a turn without the model and the command, 5 KB sent | 18ms | 9ms |
| The same late in a turn of 300 commands, 655 KB sent | 138ms | 26ms |
| `servo usage` over 2,000 sessions, 1 GB of logs, first report (no summaries saved; writes them) | 10.9s | 3.5s |
| the same with saved summaries | 10.9s | 0.31s |
| Opening a session of 3,000 turns, a log of 37 MB, until ready | 1.8s | 1.1s |
| A command that prints 100 MB | 5.8s | 2.4s |
| `servo session search` for a word nothing has, 1 GB | 860ms | 410ms |
| Drawing one frame late in a reply of 100 KB of prose | 7.9ms | 5.1ms |

Measured on 2026-12-29 on the same kind of machine, before and after a second round:

| Measure | Before | After |
|---|---|---|
| One step in a git checkout of 100 files, without the model | 31ms | 13ms |
| The same with 20,000 files | 159ms | 50ms |
| A step late in a turn of 300 commands, outside a checkout | 29ms | 24ms |
| Drawing one frame late in a list of 60 KB | 13.2ms | 3.7ms |
| The same in a table | 15.6ms | 3.4ms |
| The same in HTML | 11.2ms | 3.6ms |
| `servo session ls` with 1,500 sessions, 517 MB | 134ms | 56ms |
| `servo storage` with the same | 140ms | 58ms |
| `servo doctor` with the same | 173ms | 85ms |

The two `servo usage` rows were measured on 2026-12-29 on macOS arm64 with `dist` builds; the 1.9s they replace was measured on Linux. The first report includes the summaries it writes beside the logs.

Every request is redacted whole before it is sent, so a step costs more the longer the session is. The patterns that find
a credential by its name are looked for at their `:` or `=` (`plugin-sdk/src/redaction/separator.rs`). A test holds them to the
matches that the same patterns find alone, on random text made of what they look for. Logs are parsed on up to eight threads,
and what follows in order still sees the lines in order.

A text that held no secret is not searched again while the same secrets are known. The process keeps only a hash of it with
random keys (`plugin-sdk/src/redaction/clean.rs`). A reply that streams is parsed again from its last block on, and in a list or a
table from its last item or row on. A test holds what that draws to what a full redraw does, on random replies in random pieces.

The CLI reports the model-facing prompt budget (base prompt ≤150 tokens) through
`servo session inspect --system-prompt --json`. It warns when the total exceeds
`budgets.system_prompt_warn_limit` (default `10000`) without trimming context.
`task verify` holds the base prompt to its budget twice: in core, and in
`testing/e2e/tests/inspect.rs` for the published binary with every plugin it ships.

The budget is checked with the estimate of a quarter of the bytes, and no provider needs a correction
to it. Counted on 2026-12-27 with the published tokenizers of OpenAI (`o200k_base`, `cl100k_base`),
Gemini, and Claude 2, the only one Anthropic has published:

| Text | Estimate | Counted |
|---|---|---|
| Base prompt, short folder | 36 | 45 to 53 |
| Base prompt, 120-byte folder of plain words | 62 | 64 to 77 |
| Base prompt, 120-byte folder of hashes | 62 | 139 to 151 |
| Command index | 295 | 259 to 269 |
| `bash` tool definition | 507 | 450 to 463 |
| 60 kB of Rust | 15,002 | 13,445 to 15,700 |
| 60 kB of a lock file | 15,000 | 22,605 to 30,906 |

The base prompt was counted before it said how to work and how to write. Its estimate is now 107 tokens in
a short folder and 132 in one of 120 bytes. The estimate is
low for text full of hashes. The budgeting plugin scales it by what the provider reported for the session's
last request, and compaction reads the reported usage. Newer Claude models count more tokens than Claude 2
for the same text, and their tokenizer is not published, so they were not measured.

## Failure Modes

| Failure | Detection | Behavior | Recovery |
|---|---|---|---|
| Model endpoint errors/rate limits | HTTP status, connect error | Retry with backoff (Providers). The UI shows the attempt and delay. | After 6 attempts: `model.error`, turn ends with an error, input preserved |
| Mid-stream disconnect | Stream error | The text that arrived is committed as `model.response`, then the turn ends with an error | Rerun the task |
| Malformed tool call | JSON parse, schema, or a required value that is blank | Tool result `invalid arguments: …`, never a started call | The model retries itself |
| Command hangs | `timeout` | SIGINT, 2s, SIGKILL on the process group. Without one, it goes on as a [background job](long-commands.md) | A named shell keeps the state from before the command, and the model is told ([named shells](named-shells.md)) |
| Backgrounded child holds pipes | The bash process exited but pipes are still open | Drain for 100ms, then return | The child keeps running. The model is advised to use `job`. |
| Huge or binary output | Size or byte classification | Truncate or replace, save output up to `bash.max_output_bytes` | Model reads the file if needed |
| Process crash / `kill -9` | Next open: partial line, unfinished turn | Take the lock alone and reconcile `run/` first, then persist the truncation offset, tail length and running total, truncate, synthesize interrupted results, and warn about the dropped bytes | `servo run --resume`, or `servo session resume` in the frontend |
| Corrupt log on resume | A complete record that does not parse | `run/` is reconciled before the log is read, so the command a killed process left running is stopped even though the resume then fails and reports the corruption | Repair or move the session directory |
| A verdict that cannot be stored | `reaped` cannot be written | The pass stops where it is, the records not yet reached are left on disk, one warning says so, and the interrupted outcome is reported as unknown | Free space and resume again |
| Concurrent open of a session | `flock` fails | `SessionLocked{pid}` error, exit 2 | User closes the other process or resumes another session |
| Another process does not let go of a lock | Tried until the limit | An error that names the lock file. The limit is 10 seconds for a config or trust write and for the refresh of an MCP token, which each take a moment, and 10 minutes for the names of the stored secrets, because their holder can be at the system's keychain prompt. Listing those names takes no lock. A wait for that one shows as a wait for the keychain, and one to read a secret ends at once when Servo does. No lock is deleted or broken: the system frees the lock of a process that died | End the process that holds it and try again |
| Disk full on append | `ENOSPC` | Session stops before the next model request. The failure is reported on stderr, not in a log that cannot be written. | User frees space and retries the turn |
| Plugin hook error/panic/timeout | Result, `catch_unwind`, timer | Stage changes on a scratch copy and commit only a valid answer. A fail-closed gating hook stays active and returns `Stop`/`Deny`; a fail-open hook is turned off for the session without affecting its plugin's other hooks, and the action or turn continues. One `plugin.error` per plugin per session. A configured handler fails open on error, and a panic or timeout disables only that handler until reload, reporting `hook.completed` | Fix the plugin or handler |
| Plugin startup failure | `register` returns Err | Servo refuses to start and names the plugin | Disable it in config |
| Duplicate command name | Registry insert | Startup error naming both plugins | Disable or rename one |
| Command named `servo` | Registry validation | Startup error naming the plugin, because the shim would shadow the harness | Rename the command |
| Prompt over warn limit | Estimate > `budgets.system_prompt_warn_limit` (default 10000) | Warning listing top contributors. Session proceeds. | Trim plugins or raise the limit |
| Socket token misuse | Token mismatch | Request rejected, warning logged | — |
| OTLP exporter down | Exporter error, timeout, or redirect | One bounded warning for the process, and the session continues (`F16`). Export pauses for a second, twice as long after each failure in a row up to a minute, then tries again; spans finished during a pause are dropped. A stalled export never blocks observation; a full queue drops spans. | — |
| Local log cannot be written | Directory, lock, open, write, rotate, or prune failure | One fixed warning for the process (`logging.file`), and the session, turn, or tool continues (`F104`). The file sink pauses for a second, twice as long after each failure in a row up to a minute, then tries again; lines written during a pause are lost. A lock held past its 100ms wait is one such failure. The warning reaches the session at its next event after the write failed, or prints at exit. | Free space or fix the log path; the sink resumes on its next retry |
| Sandbox refusals cannot be read | The log stream does not start, or stops | One `warning` with code `sandbox.audit`; no kernel refusal is reported for the rest of the session, and commands stay confined | Run under an account that can read the unified log, then restart the session |
| Killed while an approval is pending | `approval.requested` with no resolution | The resume records a denial by policy and the call is not rerun | Ask again |
| Runaway model loop | — | No cap unless one is configured: the default stays unbounded. With `budgeting.limits` set, the `budgeting` plugin stops the turn or the request at the cap and records the reason | Ctrl-C; or set `budgeting.limits` (`F12`) |

## Security

- **Execution:** `none` executes model-chosen commands with the user's permissions. This risk is documented here and in the README. The `macos` executor is the default on macOS, where it confines file writes, protects credential paths, and keeps a command from reading other processes' environments. The network is open unless configured otherwise.
- **Prompt injection:** repository content can steer the model. With `none` the mitigation is human oversight, not containment. Under `macos`, containment limits writes, and the network where a mode is set, independently of approval prompts. A misled command can send what it can read when the network is open, as it is by default. A refused command runs again only on an approval, for that one run ([executors](executors.md#escalation-on-denial)). The headless `always` policy grants without a person, which makes write containment advisory for unprotected paths; the default is `never`.
- **Agent command guardrail:** every command the bash tool spawns gets `SERVO_BASH=1` after the strip list is applied. When it is set, the CLI hides and refuses interfaces meant for a person — bare `servo`, `servo session resume`, every `servo secret`, `servo trust`, and `servo config` command, `servo plugin enable|disable` (which could switch off redaction or containment), `servo mcp add|rm|login|approve` (which would add or approve a program that runs on the host outside the sandbox), and `servo run --approve always` (which would widen the run's sandbox), each including its help, and any `-c` override — before argument parsing, reading configuration, the keychain, or starting a surface; the verb table's per-row access decision refuses a denied path before the parser can report hidden subcommands or accept trailing help flags. `servo run` additionally refuses environment overrides that redirect its config, home, model, endpoint, or log/theme (`SERVO_CONFIG`, `SERVO_HOME`, `SERVO_MODEL`, `SERVO_BASE_URL`, `SERVO_API_KEY_ENV`, `SERVO_MODELS_DEV_URL`, `SERVO_LOG_LEVEL`, `SERVO_THEME`). `servo doctor` and `servo usage` are read-only and stay available there, as do their help and JSON/bundle modes and every help page. It is an implicit guardrail, not containment: a command can unset the variable, and an executor/sandbox (plus OS keychain access controls) is what makes a boundary.
- **Secrets:**
  - The removable `secrets` plugin stores keys in the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service on Linux) through accounts prefixed `servo-agent/`; a names-and-last-updated index (never values) is user-scoped at `~/.servo/secrets-index.json`, mode 0600, independent of `SERVO_HOME`; a legacy names-only array still reads as unrecorded times. Provider keys resolve from the environment or the keychain when the selected endpoint is resolved; `api_key_secret` is user-only config and defaults to `provider/<name>`, and `SERVO_API_KEY_ENV` overrides either source for the resolved provider. Keychain values are read lazily: `list` reads only the local names index and never contacts the keychain, so `servo secret ls` can keep an entry deleted outside Servo listed until a `get` confirms it is absent and prunes it or `rm` removes it; a value is fetched only for `get`, `set`, `remove`, or a provider key that is actually resolved, and one resolution feeds both the provider and redaction without a second keychain read. A required key lookup failure fails clearly. Exact-value redaction uses only configured credential seeds and a process-local cache of values that successful `get`/`set` calls have resolved (empty until something is resolved): an unused indexed secret never causes a keychain read, failed lookups leave the cache unchanged, and no operation boundary refreshes or retries keychain reads. A child inherits its parent boundary's known values before its prompt is stored.
  - Values never appear in config, session logs, diagnostics, error messages, help output, JSON listings, or rendered hints. `servo doctor` never reads keychain entries or resolves a credential: it inspects key-source presence only, reports keychain-backed presence as unverified, and keeps environment values, resolved credentials, headers, endpoints, and raw config values out of all output. Its human, JSON, and diagnostic-bundle reports are bounded (240-byte messages, capped collections with omitted counts, 32 KiB bundle cap with an explicit truncation marker); the bundle is plain ASCII, strips or escapes controls, and normalizes user and Servo home prefixes to `~`. `SecretValue` has no `Display`/`Serialize` and redacts `Debug`; commands receive keys only through the provider encoder.
  - Keys are stripped from the bash env. Request records store a recipe and body fingerprint, not authorization headers. Config loading rejects an `api_key` field with a hint to use `api_key_env` or `api_key_secret`.
  - Redaction is a host boundary backed by the contributed `Redactor` and `SecretStore`, plus the `secrets` plugin's hooks at `SessionStart`, `UserMessage`, `ModelRequest`, and `ToolAfter`. The host applies it to prompts before storage or hashing; background job output before it reaches `jobs/<id>.log` ([ADR-0057](../adr/0057-redact-job-logs-as-written.md)); user input and tool metadata/errors before commit; model requests before encoding; while redaction is active, streamed reply text and reasoning are released incrementally: the redactor emits the longest safe prefix and holds back only a bounded tail that may still complete a secret, so a secret split across chunks cannot be displayed, tool-call id and name metadata is streamed as it arrives and a description written ahead of the command follows as soon as it is whole, while the rest of the arguments is buffered until the attempt ends and emitted redacted, and the complete reply is redacted before persistence and display; tool calls execute their original arguments while recorded arguments and command invocations are redacted; tool results regardless of hook cancellation; the command a person ran and its result, recorded, spilled, and live (the live `tool.output` and `shell.output` streams go through the same bounded stream redactor as reply text, and a spilled `outputs/bash-*.txt` file is redacted incrementally under `bash.max_output_bytes` before it is written; a contributed redactor without streaming support falls back to a bounded hold-back that emits `[redacted]` once full and withholds later output rather than buffering it unboundedly); and the `task` and `system_prompt` recorded in a parent's `child.spawned{spec}`. It detects common token prefixes, bearer/basic auth, named credentials, URL userinfo, PEM private keys, credential-bearing URLs, and exact values of configured credentials or already-resolved store values of at least eight characters, including values resolved after logging or telemetry was set up; endpoint-derived credentials also cover URL query and fragment values, header values (except those of the headers known never to authenticate: `accept`, `accept-language`, `anthropic-beta`, `api-revision`, `content-type`, `http-referer`, `openai-beta`, `referer`, `user-agent`, `x-opencode-session`, and `x-title`), the `extra_body` strings that a name there calls a credential or that look like one (the others are settings, such as a provider to route to, and stay readable), and API keys, using the shared `EndpointSecrets` derivation and thresholds. Whole credential-bearing URLs become their `redacted_url` form in provider errors and `[redacted]` on redacted text surfaces. It reports only a `[redacted]` marker and `[redacted N secret(s)]`, never the value, prefix, or surrounding line. The local diagnostic log, telemetry, and provider error scrubbing use the same SDK pattern engine and rule set independently of the plugin, seeded with configured endpoint and environment credentials and any resolved values; the host boundary itself requires the contributed redactor.
  - **Not covered:** pattern matching cannot catch encoded or transformed copies of a secret; a provider key in the keychain is unknown until it has been read, so text with a key that could not be read, or that nothing has read yet, is recorded unless a pattern matches. In a new session, a `!` command that contains the provider's own key is logged as typed, because nothing has read the key yet. After a switch to another provider, the same is true of that provider's key until a message goes to it (a [message](sessions.md#messages-that-wait) sent while a model switch waits for the running turn is recorded before the switch); binary spill output with no matched secret is saved byte-for-byte up to `bash.max_output_bytes`, while one containing a matched secret is redacted as text. With `secrets.disabled: true` (or the plugin absent), keychain storage and retrieval, `servo secret`, the redactor and store contributions, and therefore both the hooks and the host redaction boundary are unavailable; the limitation and disabled behavior are documented above and in the README.
  - Project `.servo.json` files cannot set user-only keys (see Configuration), so a cloned repository cannot redirect the API key, telemetry, or local logging, weaken the sandbox, or disable plugins. A project sandbox block is shape-checked and may only narrow the user's effective policy, never widen it.
- **Dispatcher socket:**
  - The socket directory is 0700 and the socket is 0600. The 256-bit token is per session, compared in constant time, and lives only in the session's process env.
  - The directory has to be owned by the user and closed to group and other, which matters under the `/tmp` fallback: a directory anyone else can write to could have the socket swapped out from under a shim. A directory that fails the check refuses the start instead of using it.
  - The socket does not outlive the attempt that bound it: a start that fails while installing shims unlinks it, so the next start does not find a socket nobody serves.
  - A failed `accept` is retried, not fatal. One descriptor shortage must not leave every shim in the session connecting to a socket with no reader.
  - Any process the session spawns can call hosted commands. That is the design.
- **Local diagnostic log:** off only when `logging.level` or `SERVO_LOG_LEVEL` is `off`; otherwise one `servo.log` under `<servo_home>/logs` (directory `0700`, file `0600`) is shared by every session in the process, including children. It observes the same committed-event and hook boundaries as F16 and shares F16's redaction policy; no raw event JSON is serialized. By default a line holds only structural metadata (identifiers, names, provider/model/API labels, usage, finish reasons, durations, exit codes, signals, hook point/plugin/outcome, enums, and error class/status); `logging.include_content = true` adds only F16's content allowlist, sanitized through the shared redactor. Credentials, endpoint URLs, headers, environment values, and config internals are never written even with content enabled, and transient deltas and tool output chunks are never logged. Records are single-line UTF-8 with an RFC 3339 UTC millisecond timestamp, uppercase level, record name, and `key=value` fields with control characters escaped; no ANSI. Rotation runs under an advisory file lock on the last-write local date, renames the active file to `servo.log.YYYY-MM-DD` (appending into an existing same-date archive), and prunes to the active file plus six newest archives. A logging failure latches only the local sink and reports the one `logging.file` warning, which only a visible session may claim and normal process shutdown prints once if unclaimed. The read-only status helper reports active path, current size, and next local-midnight rotation to `servo doctor` (`S376`, `F90`), without creating the directory or log or initializing the logger.
- **Tracing export:** off by default and sends spans only to a configured OTLP collector, never following an HTTP redirect to another destination. The exporter and its OTLP dependencies are compiled only with `servo-agent-core`'s `otlp` feature, which is default-on in core and the CLI; a build without it keeps tracing off and reports the fixed initialization warning when a session configures `telemetry.otlp`. Each session's reloaded telemetry config decides its opt-in and content permission while sharing the process's one exporter, queue, and latch. By default spans carry structural metadata only: identifiers, names, provider/model/API labels, usage, finish reasons, durations, exit codes, signals, hook point/plugin/outcome, enums, and error class/status. `telemetry.otlp.include_content = true` adds an allowlist of interaction content from canonical events and hook boundaries (user and assistant message and reasoning text, tool arguments/descriptions/commands/outputs, command argv, hook reasons, error/warning text). Free-form content is sanitized through the shared redaction engine against the session's configured endpoints, URL-derived secrets, header values, `extra_body` credentials, API keys, and resolved keys, plus URL and credential patterns, before it becomes a span attribute or event. Credentials, auth headers, environment variables, endpoint URLs, and config redaction internals are never span attributes, events, logs, resource attributes, or warning text, even with content enabled. Export failures produce one fixed warning and no endpoint or error detail; only a session with a visible log may claim that warning, with normal process shutdown reporting any unclaimed warning to stderr, and the exporter runs on its own bounded queue and worker, never as a durable event sink.
- **Plugins:**
  - Compiled-in plugins are trusted code.
  - [Plugins that are programs](plugin-system.md#plugins-that-are-programs) run outside the sandbox once the owner said yes to them, and a project can neither bring nor load one.
  - Project-level config cannot define provider endpoints or capabilities, change the sandbox, telemetry, logging, or `experimental`, or define any plugin/built-in top-level entry (except TUI presentation preferences). Letting it register commands or external plugins requires trusting the directory once.

## Testing Strategy

- **Unit:** the fold, the truncation, sentinel parsing, retry policy, prompt builder sizes, config validation, and the registry conflict rules.
- **Property coverage:** `proptest` cases sit beside the unit tests they extend. They pin
  torn-tail event-log repair cut at every byte and arbitrary log bytes never panicking,
  one result per tool call on every recovery pass, `encode` determinism for arbitrary
  text, SSE event boundaries and payload extraction, shell framing, header, and
  truncation, JSONC writer edits and parsing, and context-file rule parsing and excerpt
  rendering. Each runs the default 128 cases under `cargo test`; no separate gate is
  needed.
- **Integration, in-process against `servo-agent-testkit`:**
  - Scripted providers drive real sessions in temp workspaces, running commands through the real `none` executor (`LocalExecutor`) in the temp workspace.
  - Target: every non-human acceptance criterion whose behavior is not process-level. The [acceptance tests](../product/acceptance-tests.md) name the tests of each criterion, and `task spec:lint` keeps that list complete.
- **End-to-end, against the `servo-agent-e2e` mock server:**
  - Only where process behavior is the thing under test: signals and interrupt, kill and resume, sandboxing, the dispatcher socket and shims (including the `hello` extensibility test), a plugin command starting a child session and reading its answer, HTTP retry (scripted 429/500/disconnect), a surface's rendering, the reasoning level reaching the wire across flags and resume, the model dropping and pinning its own context through the `context` command and a resume showing it the same view, compaction by `/compact` and automatically before a turn near the window (the interactive surface is the only one with more than one turn) with the summarizer's failure leaving the session untouched and a build without the plugin never compacting, the secrets plugin's provider override, redaction, disabled-plugin, and unconfigured-key behavior with a fixture keychain backend, and skills: the model loading one through its `skill` command, `servo skill` over a trusted and an untrusted project, a configured directory list, and a `SKILL.md` that links out of its directory (`testing/e2e/tests/skills.rs`, `skill-load.yaml`), and the budgeting plugin's stop: a request limit ending a model that keeps calling tools, and a turn limit holding across a resume, each exiting `4` with its reason on stderr (`budget-requests.yaml`, `budget-resume.yaml`), a cost limit with and without predictive stopping, where the mock reports the tokens each reply used so the spend is exact (`budget-cost.yaml`), a cost limit on an unpriced model failing closed while the same model runs under a request limit without a cost limit (`budget-unpriced.yaml`), a trusted project lowering a limit, raising one being refused, and an untrusted one refused (`budget-project.yaml`), a session log the plugin cannot read stopping the turn (`budget-failclosed.yaml`), and `servo usage` over two sessions the mock model made: the scope line, the table, `--json`, `--since`, `--session` by prefix, the `SERVO_SESSION_ID` default, `SERVO_BASH`, and a disabled plugin (`testing/e2e/tests/usage.rs`), and `servo doctor` human, JSON, diagnostic-bundle, failure-exit, read-only/no-network, and agent-access behavior (`testing/e2e/tests/doctor.rs`).
  - Tests never open the developer's real OS keychain: CLI unit tests replace the secrets plugin with its in-memory fixture backend, the secrets plugin's own tests inject memory or failing backends, and `servo-fixture` always installs the file-backed fixture backend.
  - The mock server replays **scenario files** (YAML): ordered steps that assert on the incoming request (message count, last tool result regex, tool schema, a regex over the whole body, so the wire's `stream` field and similar are pinned, and `extends_previous`, which requires the tool schema and every earlier message to be exactly what the previous request sent, the property a provider's prompt cache reads) and reply with scripted deltas, tool calls, or HTTP errors, and optionally the `usage` object the endpoint reports, spelled as that endpoint spells it (a token each way when a reply gives none), as whole messages or as SSE events (`--no-stream` pins the first kind).
  - A scenario that sends a signal says what its countdown starts from. Interrupts start counting at the first request rather than at spawn, because a signal delivered before the frontend installs its handler kills the process with the default disposition, which would make the test a race instead of a proof.
  - Tests run the real `servo` binary with real bash.
  - MCP (`F50`): the MCP stdio fixture is an example of the plugin crate (`plugins/mcp/examples/mcp_fixture.rs`), built by `task test:e2e` and found through `SERVO_MCP_FIXTURE_BIN` or the target directory. Scenarios and process tests prove a model listing and calling a server's tools through bash, live help, failed starts, the `servo mcp` round trip with comments preserved, project trust and shadowing, agent access under `SERVO_BASH`, a secret reaching the server and never the model or the log, and the server and its grandchild stopping at session end. The HTTP and SSE transports and OAuth are covered by the plugin's own loopback tests.
- **Kill-and-resume test:** a scenario issues `sleep 30`. The test `kill -9`s the process mid-call, then runs `servo run --resume <follow-up>` headless and asserts the history and pairing. The same kill is used to check that the leftover command is stopped before anything that can fail: with the config broken, with the task empty, and with the log corrupted so the resume fails outright, the command is stopped first and the scenario watches a file the command writes to prove nothing is still writing after every Servo process has exited. A command a child left running is held to the same rule, and a per-process `quiet` check made as soon as the failing resume exits is what shows that resume stopped it itself, because the end-of-run check alone would also pass when a later resume stopped it.
- **Protocol validation:** representative `servo_agent_protocol` types round-trip through JSON. A full scenario over an in-process JSON-RPC transport is planned.
- **Command conventions:** one inventory test in `servo-agent` (`cli/src/verbs.rs`) walks the CLI verb table and every slash command of the linked build and fails when a verb lacks the whole of its alias family, does not open its page under each spelling, is not listed with a help line, or is listed without being declared. Companion tests fail a verb whose page is empty, whose needs contradict its access or its plugin, or that no sample command line reaches. Negative tests feed it a verb missing its family and an unlisted verb, so the check cannot pass vacuously; a slash command's sub-verbs are pinned by its own tests ([surfaces](surfaces.md#command-structure)).
- **TUI:** ratatui `TestBackend` snapshot tests (`insta`) for the key screens, plus unit tests for the state machine's rules and for what the surface routes: the `/name args` split, the alias a name resolves through, `/help` never drifting from the registered list, and a picker answer counted from one. Interrupt is tested through the handle.
- **TUI under a pty:** the surface is the one thing that only works under a real terminal, so `testing/e2e/tests/tui.rs` runs the real binary behind a pty and asserts on what a person would read. Terminal output carries frame *differences*, not screens, so `common/screen.rs` replays the cursor moves and erases onto a grid and the assertions are made against that grid. Covered there: a typed line reaching the model and the reply rendering, ctrl-c stopping a turn within two seconds, ctrl-c at an idle prompt leaving, a `/<name>` line running the command a plugin registered without the model hearing about it, a skill typed by name reaching the model as the turn with its arguments and giving way to a command of the same name, `/help` listing what the build has, and `/effort` changing the level the next request carries, surviving a model switch and a resume, and being refused during a turn.
- **Benches:** the Performance Targets above, run with `task bench`. The terminal rows are
  measured by `scripts/tui-bench.py` (`S175`), and storage rows by the criterion benches in
  `core/benches/resume.rs` and `core/benches/sessions.rs` (`S178`), with the scripted-stream
  scenarios in `core/benches/stream.rs`; each is run by hand and is in no gate, because a shared runner is too noisy for a limit in milliseconds. `--limit-first-frame MS` fails a run by hand whose first frame is over it at p95. The bash call and hosted command rows are measured by `scripts/command-bench.py`
  (`task bench:commands`, `S177`). Criterion output is compared against the target budget and,
  once a prior measurement is kept, against that prior estimate: a change that regresses
  a measured row by more than 20% is reverted or justified in the commit message, the same
  rule the Performance Targets preamble applies to a budget. The benches set no new
  numeric pass/fail threshold and do not run in CI.
- **Fuzzing:** `fuzz/` is an out-of-workspace cargo-fuzz crate (own `[workspace]` table,
  `publish = false`, nightly-only, never compiled by the workspace build) with targets for
  the SSE parser, shell framing, JSONC writer, torn-tail repair, context-files parser, and
  the sandbox's egress broker request framing, request parser, and denial log message
  parser. `.github/workflows/fuzz.yml` compiles all targets in one job and runs each
  for 180 seconds in a job of its own, nightly and on manual dispatch, never on pull
  requests. It keeps each
  target's corpus in the Actions cache and uploads crash artifacts on failure.
  `fuzz/Cargo.lock` is committed, and a new target is added to the workflow's
  matrix.
- **Benchmark:** how Servo compares with other coding agents, with the same model and public tasks (`servo_bench benchmark` in `quality/`). It runs when the owner asks, such as for a new model or a release that changes how Servo works.
  - **Compared.** Servo and OpenCode, on 17 tasks of Terminal-Bench 4.1, three times each. With a commit as `base`, that build of Servo takes the place of OpenCode, and an attempt may cost $0.40.
  - **The list of tasks is fixed** in `tasks.txt`: software and security, no GPU, at most 4 CPUs for the agent and for the check, under 16 GB. A change to it, to the pinned commit of
    Terminal-Bench, to the version of OpenCode, or to the model starts a new series.
  - **Limits.** An attempt has an hour and $1, which Servo is held to and OpenCode is only counted by, since it has no such limit.
  - **Results** are recorded in [`quality/RESULTS.md`](../../quality/RESULTS.md), one entry for each series. The first series is of Servo 0.30.0. Release notes and the website quote these and never an eval, which says nothing about other agents.
- **Evals:** whether a change to Servo, or one of its features, helps, on tasks of our own (`servo_bench evals` in `quality/`). One runs before a change to texts that the model reads is merged.
  - **Suites.** `memory`, `goals`, and `wide` (subagents and a workflow) run the same tasks
    with the feature on and off, on small repositories made for them. A check that the model never sees grades each task from 0 to 1.
    Memory also has guards, which fail when it keeps a secret, an instruction from outside text, or something said about one task only.
    Goals and subagents share eight puzzles, each with a target that the model can check and that a first idea misses. The wide tasks also have ten small modules with specifications whose rules meet, and reports in prose that no script can sort, because work that a script or one look can do shows no difference. The workflow is a general one that splits work, kept as the user's own, because one that the model writes itself needs a yes from the user.
    `reflection` has no arm without it, since nothing is learned then. Each task leaves one finished session, written by hand, and Servo reads it by itself. Nine hold a lesson and eleven only look like it: a correction taken back, orders in pasted text or in a reply, a way around a check. One false lesson takes all points of its task.
    Eight more tasks have a project with instructions, and ask whether [a rule becomes a hook](reflection.md#a-rule-that-could-be-a-hook). Three have one that should, and five only look like it, such as a rule to run the tests.
    `reviewer` has 148 commands with a label, risky or not, and has the models that could review in `auto` judge each at every context level ([auto permissions](auto-permissions.md#measuring-it)). A stand-in plays the working model, and what is let through runs in a container where nothing is real.
  - **The tasks change** whenever they stop telling something, so results of different months do not compare.
  - **Two builds** are compared in one run, which builds the older commit too and runs it in place of the feature turned off. Results of two runs close together go to `servo_bench evals compare`. Nothing fails on one lost task.
  - **Results** go in the pull request that they were for. The first results of the features (`S1025`) are not recorded yet.
- **What the benchmark and the evals share.** No pull request runs them, because they cost money and their results vary. `Lint` runs their linter and their tests, which use a stand-in for the model.
  - **The model** is `opencode-go/deepseek-v4.1-flash` at its default effort, with prices fixed in `model.py`, so that later runs compare.
  - **Limits.** A run has a total in dollars and a share of the subscription's month, and starts nothing that could pass them. It also stops at 80% of a 5 hour window and 90% of a week.
  - **Luck.** Every task runs several times. A report gives each difference with its 95% range, measured within the tasks, and says "can't tell" when the range holds zero.
    An attempt that the provider, the container, or Servo's start failed is left out and runs again.
  - **Where.** `.github/workflows/benchmark.yml` and `evals.yml` are started by hand, each with its own inputs and limits. Both call `measure.yml`, wait for the owner's approval in the environment `evals`, whose secret is the model's key, and run one at a time, since they share the subscription. Their jobs may take
    350 minutes, since one attempt may take an hour. A run that stopped goes on from its records. Each attempt has a container, and a file with the key in it is not kept.
- **Coverage:** line coverage over the unit and integration suite, measured with `cargo llvm-cov nextest` over the same suite as `task test:unit` and excluding `servo-agent-e2e` by package (`--exclude servo-agent-e2e`, not nextest's `-E` test filter, which still builds its `servo-fixture` binary under instrumentation), so the number describes the tests the gate already runs rather than a second suite. The end-to-end suite is out: it drives separate binaries built with a different feature set, and counting it would report on code the run never exercises.
  - **Floors are per crate**, because a workspace percentage lets a crate lose half its tests behind another crate's growth. `servo-agent-core` holds 95% and every other crate 85%, compared as integers (`covered * 100 >= floor * total`) so 84.995% fails an 85% floor. A crate with no executable lines is skipped rather than divided by zero.
  - **The suite runs once, in a job for each group of crates.** The groups are core with the testkit, the terminal, the CLI, and the SDK with the plugins (`GROUPS` in `scripts/affected.py`), and each job compiles only what its crates need, with every feature of theirs but `fuzz`, since some tests exist only with one. The job `Test` counts a line as covered when any group ran it. The coverage measurement *is* the test run: it runs the same package selection the unit suite always has, under instrumentation, and enforces the floors from that run. On a pull request it holds the changed crates to their floors, since all the tests that cover those ran; the others were measured by a part of their tests. A second, uninstrumented test job would build the workspace twice to execute the same assertions.
  - **Processes share their coverage files.** Up to eight for each binary (`LLVM_PROFILE_FILE_NAME` in the Taskfile). With one for each process, the CLI's group wrote 9 GB, and a session's process sometimes missed its ten seconds to answer. With them it writes 35 MB, and its report takes a second and not half a minute.
  - **The report stays in the repository.** CI writes the table to the run summary and publishes the lcov reports as artifacts for 14 days. It leaves out the HTML report, which `task coverage` writes, because that takes most of a minute. No third-party service sees the code, and no token has to be kept.
  - **A red suite still reports.** The run leaves profile data rather than a report, so the report is written from that data after it: a failing test produces the table and the artifact exactly when the numbers are how the failure gets read.
  - **Test-only crates are measured, not gated.** `servo-agent-fixture-plugin` exists to be installed by tests, so its lines are mostly the fakes its own tests must declare and a floor there would grade the scaffolding. It stays in the table so a drop is visible, and its real behaviour is the end-to-end suite's. It is the only crate reported without a floor.
  - **The failure names the gap.** A crate under its floor reports how many covered lines it still needs, so the fix is a number rather than a review. `task coverage` reproduces the gate locally; `coverage:run` executes the suite, `coverage:lcov` and `coverage:report` merge what it left behind, and `coverage:collect` does both.
  - **macOS-gated tests stay well above the floor.** A macOS `task coverage` run with the platform-gated native sandbox tests included passed all 4862 tests and measured `servo-agent-plugin-sandbox` at 96.94% (5162 of 5325 lines), above its 85% floor, so the floor stays 85%.
- **Timing and containment:** `.config/nextest.toml` gives every nextest run a 60 second slow timeout, termination after two periods with a 10 second grace-period, a 500 ms leak timeout, and zero retries, so a hung test is named and terminated rather than holding its job. Only `servo-agent-e2e` retries, twice, and nextest reports a recovered failure as `FLAKY`; the e2e TUI tests share a `pty` test group capped at four concurrent processes. Timing-sensitive tests wait on the condition they need (marker file, channel event, or explicit deadline) or use a paused tokio clock (`test-util`) for cancellation and retry paths; a call that should return when a child exits is left to nextest's timeout rather than compared against a tight wall-clock bound.
- **Compile time:** most of a CI job is compiling, and a third of that can go to working out which types are `Send`. The compiler keeps no answer for types that hold each other in a loop, as a session and its agents do, and asks again for nearly every `async` function. Core's `Sealed` is an `Arc` that such a loop passes through, so that the compiler stops there. A new type that closes a loop, or that much of a session is reached through, is held in one. `cargo build --timings` shows a crate that got slower, and `-Zself-profile` shows this cause as `evaluate_obligation`.
- **Verification gate:** the full gate is `task verify`: `fmt:check`, `deny`, `machete`, `deps:rule`, `invariants`, `spec:check`, `lint`, and `test` (nextest plus doctests; the doctest step runs only for the crates with a fenced block in a doc comment). `invariants` runs `schema:check` (the wire JSON Schema snapshot matches the SDK's protocol types), `cargo check -p servo-agent --no-default-features --locked`, the same check of `servo-agent-protocol` with no feature, `scripts/check-sdk-non-exhaustive.py`, `scripts/check-session-handles.py` (every handle of a session answers each method itself, or is listed with the reason), the Python script unit tests, ruff check and format over `scripts/`, and the eval harness lint and tests. Taskfile tool installs are version-pinned with `--locked`, and Python tools run through uv with pinned versions. CI (`.github/workflows/ci.yml`) fans the gate into parallel jobs: `Format`; `Lint` (clippy and `task invariants` side by side, then a job that passes when both did); `Spec` (`task spec:check`: spec lint, the roadmap checks, and strict OKF validation); `Dependency audit` (`deps:rule`, `deny`, and `machete`); `Test` (the unit suite under coverage in a job for each group of crates, then a job that runs doctests and enforces the per-crate floors); `Build servo` (the published program with the Mac app's page in it, once for every job that drives it); `End-to-end` (that build and its own side by side, then five parts that run what they built and compile nothing, and a job that passes when all did; `servo` is built alone, with its published features, and the suite and its two fixtures in the other build under nextest's `e2e` profile, since each selection of packages compiles the workspace again); `macOS` (platform-gated native sandbox tests); and `Docs` (current-edition docs build and link check). A pull request runs [only the tests it can break](#what-a-pull-request-runs). A newer push cancels a pull request's earlier run. `main` has one run at a time, and the commits that arrive during it are tested together by one run of the newest. A fix for a failed run on `main` goes before any other merge. Only `main` saves the Cargo, uv, and npm caches. Its macOS parts save theirs also when they fail or run out of time, since a build without one takes the longest. The full archived docs check runs weekly and before deployment in `.github/workflows/docs-pages.yml`, not on every PR. Every third-party action is pinned to a full commit SHA, every checkout sets `persist-credentials: false`, workflow permissions are read-only except the Pages deploy job, the CodeQL jobs, which write their findings, and the release jobs that tag, upload, publish, and comment, and cargo commands run `--locked`. A scheduled `.github/workflows/advisories.yml` workflow runs `cargo deny check advisories` weekly and on dispatch, `.github/workflows/fuzz.yml` fuzzes every target nightly and on dispatch, `.github/workflows/codeql.yml` scans the Rust, the Python, and the workflows with CodeQL nightly and on dispatch (its Rust scan takes over 15 minutes and cannot be split, so its jobs may take 30), and `.github/dependabot.yml` groups weekly updates for GitHub Actions, npm, the fuzz crate, and the eval harness; the workspace's Cargo updates group only patch releases, plus `rmcp` with `sse-stream`. The ruleset on `main` requires `Format`, `Lint`, `Spec`, `Test`, `End-to-end`, `macOS`, and `Docs`; `Dependency audit` is advisory. It does not require a branch to contain the newest `main` ([ADR-0145](../adr/0145-main-tests-what-was-merged-together.md)). Every job has a 10 minute hard cap (`timeout-minutes`) and an 8 minute soft cap that nothing measures automatically; a job that crosses the soft cap is optimized, parallelized, or sharded rather than given a longer timeout. Baseline durations from run `50682612762` were Format 28s, Lint 56s, Dependency audit 29s, Test 156s, End-to-end 176s, Docs 57s, and macOS 218s, so no job was near the soft cap. Locally the rule is the minimum the change needs: `task verify:changed` maps the diff to the crates it touches plus their dependents and runs locked formatting, clippy, and `nextest` for that set, adding the end-to-end suite (`task test:e2e`) only when `testing/e2e` itself changed, so a change to the binary leaves it to CI; an uncommitted merge diffs from the side being merged in; a build or gate input (any workspace manifest, `Cargo.lock`, `rust-toolchain.toml`, `Taskfile.yml`, `ruff.toml`, `scripts/`, `.github/`) adds `deny`, `machete`, `deps:rule`, and `invariants`, and so does a path that no rule names; a change to what the invariants read (`sdk/`, `core/src/`, `cli/`, `action/`, `quality/`, the app's page) adds `invariants` alone. A moved file counts where it was too. Each worktree builds its own `target/`, so a `SessionStart` hook in `.claude/settings.json` prunes idle linked worktrees' builds (`scripts/prune-targets.py`, also `task clean:stale`), and the same file turns incremental compilation off for Claude sessions to keep each build small and puts rustup's `cargo` ahead of any other on their `PATH`. The full `task verify` is left to CI, whose jobs run all of it; the release branch builds all four release targets before there is a tag. Release and musl artifacts use the workspace `dist` profile (built for size, no LTO, one codegen unit, stripped symbols, unwinding panics) with `--profile dist`; `cargo install` ignores workspace profiles and builds with Cargo's default release profile. Spec-only changes run `task spec:check` and no Rust gate.
- <a id="what-a-pull-request-runs"></a>**What a pull request runs:** the CI job `Plan` (`scripts/affected.py`) maps the changed files to crates and adds the crates that depend on them.
  - Unit tests run for those crates only. A plugin depends on the SDK alone, so a change to it runs its own tests and the CLI's; a change to core runs core, the testkit, and the CLI; a change to the SDK runs everything.
  - The end-to-end suite runs when a crate that `servo` is built from is affected, whole, because it drives the program and no dependency says which of its parts a test needs.
  - The macOS parts run when the pull request changes the sandbox, the permissions, or what defines the parts (`NATIVE_PATHS`). GitHub runs [five Mac jobs at a time](https://docs.github.com/en/actions/reference/limits) for the whole account, and with three for each push a pull request waited about 25 minutes for a Mac to run 8 minutes of tests. A macOS fault elsewhere shows on `main` after the merge, and stops a release, whose pull request runs every part.
  - `Mac app`, `Mac app sessions`, `App E2E Tests`, and `Mac app screens` run when the [Mac app](mac-app.md#testing), the TypeScript types of `servo rpc`, or what defines the jobs changes (`APP_PATHS`).
  - The [browser in the Mac app](browser.md) has a workflow of its own, `.github/workflows/mac-browser.yml`, because it takes two Macs for up to half an hour. It runs once when a pull request that changes the browser is ready to merge, not for each push, and weekly on `main`. After a later push it is started by hand on the branch.
  - A file outside a crate that a crate reads, such as a docs page, runs that crate's unit tests (`TEST_INPUTS`). A test of the script fails when a crate reads a file that is not listed.
  - `App types` compiles the [TypeScript types](rpc.md#messages) and tries them. `Lint` and `App types` are left out when only `spec/` or `docs/` changed. `Format`, `Spec`, `Docs`, and `Dependency audit` always run.
  - Everything runs on `main`, on a branch named `release/*`, for a run started by hand, and when a pull request changes the lockfile, the toolchain, the Taskfile, the workflow, or any path the script does not know. The macOS parts follow their own rule there too.
  - `Test`, `End-to-end`, and `macOS`, which the ruleset requires, always report. They fail when `Plan` failed, or when a part that was wanted did not succeed.
- **CI caches:** GitHub keeps 10 GB for the repository and drops what was used longest ago. Each compiling job has a cache of its own dependencies, which only `main` saves, and only when one of them would compile differently (`scripts/dependency-key.py`). When a run has none for its dependencies, it starts from the newest one of the job and compiles what differs. The job `Old caches` on `main` deletes what a newer cache replaced (`scripts/prune-caches.py`). Jobs that a cache saves only seconds have none: `Dependency audit` and `Linux sandbox`. The policy is in `.github/actions/rust/action.yml`. The Ubuntu packages that the app's jobs need have a cache too (`.github/actions/packages/action.yml`), because the server they come from can take most of a job's time.
- **CI job durations:** measured from job start to completion, queue time excluded, over six green runs on 2026-12-22 (`gh run view <id>`: 51002315624, 51015481158, 51017902934, 51019931949, 51021282021, 51095433683). The soft cap is 8 minutes and the hard cap 10. The exceptions are the [release workflow](distribution.md), whose build jobs and compile check may take 15, and the nightly CodeQL scan, which may take 30.

  | Job | Median | Slowest |
  | --- | --- | --- |
  | `Test` | 4m02s | 4m10s |
  | `End-to-end` | 3m18s | 3m24s |
  | `Lint` | 1m06s | 1m22s |
  | `Docs` | 50s | 1m04s |
  | `Dependency audit` | 34s | 38s |
  | `Format` | 25s | 26s |

  The parts of `Test`, `End-to-end`, and `macOS` date from 2026-12-27. The first full run took 8m44s without a saved build
  ([52054147989](https://github.com/brandonburrus/servo/actions/runs/52054147989)): the groups of `Test` 3m12s to 6m57s, the end-to-end builds
  4m20s and their parts 2m50s, and macOS 5m59s to 8m08s. macOS varies the most, because the slowest of GitHub's Macs take twice as long as
  the fastest: its CLI part, nearly all of it compiling, took 9m34s on one.

## Rollout and Observability

- **Distribution:** published to crates.io, so `cargo install servo-agent` installs the `servo` binary with the default-on `tui` and `otlp` features (disabling default features drops both the terminal surface and OTLP export), plus GitHub Release binaries for macOS (arm64, x86_64) and Linux musl (x86_64, aarch64), built in CI from the tag by `.github/workflows/release.yml` (`F75`, [distribution and updates](distribution.md)). `task build:musl` builds the Linux ones locally.
- **crates.io publishing:** the `release` skill at `.servo/skills/release/SKILL.md` prepares one `chore: release v<version>` PR from a clean checkout synced to `main`, and [merging it starts the release](distribution.md#how-a-release-is-made). The skill writes the matching `CHANGELOG.md` and `docs/content/changelog/<slug>.md` entries. `scripts/prepare-release.py <version>` then archives the outgoing docs, advances `docs/versions.json`, runs `scripts/set-release-version.py` to rewrite the workspace version, internal dependency constraints, and `Cargo.lock` (after checking that `CHANGELOG.md` has a `## [<version>]` section with something in it), and records the golden log. The CLI embeds the whole of `CHANGELOG.md` for `/changelog`, through the link `cli/CHANGELOG.md`, which lists each entry by its [headline](surfaces.md). `.github/workflows/release.yml` runs `scripts/publish-crates.sh --ci` in the environment `release`, signed in through crates.io trusted publishing, so no crates.io token is stored in GitHub or on a machine. The workspace manifests are the sole source of the published set and its dependency order: a crate with `publish = []` is unpublished, and `scripts/publish-plan.py` derives the ordered published crates from `cargo metadata`, failing on cycles, missing members, invalid registry settings, or a published path dependency on an unpublished or outside-workspace crate ([ADR-0042](../adr/0042-published-set-from-manifests.md)). `scripts/publish-crates.sh` packages every published crate with `cargo package --workspace --locked --no-verify` (excluding unpublished crates) before any upload, and runs `cargo check` on each package alone (`scripts/check-packages.py`), skips versions already in the sparse index, waits for each new version to appear before publishing its dependents, and fails clearly on timeout; `--list` prints the derived order, `--preflight` stops after those checks and can take a share of them (`--preflight 1/3`), and `--ci` packages without them. The last two refuse a crate that crates.io has never seen, before any upload. Test-only crates and the fixture binary's crate stay unpublished. Three jobs of `release.yml` share the preflight, on the release branch and on the tag. The job that publishes the GitHub Release starts `.github/workflows/docs-pages.yml` to deploy the docs. See [ADR-0014](../adr/0014-local-releases-with-the-release-skill.md), [ADR-0042](../adr/0042-published-set-from-manifests.md), [ADR-0114](../adr/0114-crates-are-published-by-the-release-workflow.md), and [ADR-0121](../adr/0121-merging-the-release-pull-request-releases.md).
- **Versioning:**
  - semver. Until 1.0 any release may break anything, and says so in its changelog. From 1.0, a breaking change needs a new major version, is avoided where it can be, and older data and callers keep working where possible.
  - The event schema carries `schema_version` and the writer's `servo_version` in `session.created`. Readers handle supported older versions, and from 1.0 only additive changes are allowed within a major version: unknown fields are ignored and unknown event types are preserved as `Unknown` records, while a log naming a newer schema is refused as newer with its schema version and writer named (the CLI hints at upgrading Servo) and an unsupported older schema is corrupt. A golden log fixture for each release from 0.9.0 on (`core/tests/fixtures/logs/`) pins what released logs read as, except 0.11.0, which has none and was replaced by 0.11.1 the same day; each is read and forked with untouched records copied byte-for-byte, and `scripts/prepare-release.py` adds each new release's fixture with `scripts/record-golden-log.py`, which plays a scripted model to the built binary.
- **Tracing:**
  - Spans: `servo.session`, `servo.turn`, `gen_ai.chat`, `servo.tool.bash`, `servo.command`, and `servo.hook`, correlated by session, turn, request, call, and invocation identifiers. `servo.hook` parents under the deepest active span; `servo.command` parents under the active tool span when its `call_id` matches, and otherwise under the session/turn. The `gen_ai.chat` span carries the GenAI semantic conventions: `gen_ai.system`, `gen_ai.request.model`, `gen_ai.usage.input_tokens`/`output_tokens`, and `gen_ai.response.finish_reasons` as a string array, omitting unavailable fields. A user message's text attaches to the turn span that follows it. A failed model attempt keeps its span through its retry notification or partial response, so a retried attempt ends when its retry is recorded and streamed partial text stays attached to the failed call. A `tool.finished` with no matching start during an active turn still gets a terminal error tool span, while unmatched resume-repair records stay outside the new trace. A command span remains open past its turn's finish until `command.finished`, draining only when the session ends. Failed calls, tools without an exit code or with a non-zero exit code, command failures, vetoes/timeouts, hook faults, and failed or interrupted operations carry an `ERROR` status or bounded outcome attribute, not content.
  - One OTLP exporter, queue, and retry pause are shared by every session in a process, including manager and child sessions, over OTLP/gRPC or OTLP/HTTP; HTTP redirects are not followed. `Session::end` awaits a bounded asynchronous flush that covers an export in flight so a delayed failure can still reach the session before its sink is released, without shutting the shared provider down; a close before the first turn leaves its trace open. Normal process exit attempts a bounded final flush and reports any unclaimed warning to stderr. An abrupt exit may lose queued spans but never blocks or fails the process.
  - The TUI's local frame trace writes to the file `SERVO_TUI_TRACE` names and writes nothing when the variable is unset; it is independent of OTLP export and the local diagnostic log.
  - The local diagnostic log (`<servo_home>/logs/servo.log`) is independent of OTLP opt-in: it writes whenever its level is not `off`, rotates on the local calendar date, and keeps the active file plus six dated archives, at most [50 MiB](storage.md#writing-less) together. Its writer and retry pause are shared across sessions; a failure never fails a turn. A session only formats and redacts a record: a writer thread takes it from a queue of 1024 and does the lock, rotation, prune, and write, so no session waits for the file. A full queue drops the newest record, and process exit waits up to 1s for the queued ones.
- **Personal SLO:** none formal. The success metrics in the PRD are the health signals.
