# Tech Spec: servo

**Status**: Draft for review · **Owner**: @brandonburrus · **Last updated**: 2026-12-08
**Product spec**: [product-spec.md](product-spec.md) · **Deep dives**: [tech/plugin-system.md](tech/plugin-system.md), [tech/protocols.md](tech/protocols.md) · **Decisions**: [adr/](adr/README.md)

## Summary

servo is a single Rust binary built from a small core and compile-time plugins. The core runs a fixed agent loop. That loop gives the model one `bash` tool, talks to any OpenAI-compatible Chat Completions endpoint, and records every event to an append-only per-session log.

All other capabilities enter through a plugin registry. Model-facing capabilities are **commands**: executables on the bash `PATH`, listed as one line each in the system prompt and documented through `--help`. Human-facing capabilities are hooks, slash commands, and frontends, and the terminal UI is itself a plugin. Plugins can also drive sessions through the same session API the UI uses, which is what lets subagents, `/btw`, and workflows ship as plugins and not as loop features.

M0 is fully specified here. M1 to M3 are designed to the depth needed to prove the M0 extension points hold.

## Product Context

The PRD defines M0 as features F1–F7: loop and bash, plugins and command index, TUI, persistence, inspectability, background jobs, evals. The design-relevant requirements are:

- **The core stays small and fixed.** Zero loop changes in M1–M3. Every built-in, the TUI included, can be disabled.
- **The model-facing surface stays tiny.** The base prompt is ≤400 tokens and there is exactly one tool.
- **Crash safety.** 100% of sessions killed mid-turn resume with full history.
- **Byte-exact request reproduction.** A verbatim response log.
- **Ships in M0:** headless `servo run`, used by evals inside Linux containers.

## Constraints and Assumptions

### Hard constraints

- Rust, single static binary per platform. macOS first. Linux is required in M0 because evals run a Linux musl build inside benchmark containers. Windows comes in M3.
- Frontier models only. No prompt scaffolding for weaker models.
- No PTY: commands run with stdin closed and no controlling terminal.
- License split: `servo-protocol` and `servo-plugin-api` are MIT. Everything else is FSL-1.1-MIT ([ADR-0006](adr/0006-licensing.md)).
- M0 runs commands unsandboxed with the user's permissions. Nothing in the UI says so; the risk is stated here and in the README.

### Assumptions made in autopilot (review these)

These were decided without a question round to finish the design. Each one is cheap to reverse before M0 code exists.

| # | Assumption | Why | Reverse if |
|---|---|---|---|
| A1 | Background jobs are a `job` **command** from the jobs plugin. They are not a `background` field on the bash tool. | Keeps the tool schema at three fields. Jobs become disableable like every other feature, consistent with "everything is a command". | Evals show models reaching for `nohup … &` despite the index line |
| A2 | Inside a call, stdout and stderr are merged into one stream (`2>&1`) | Matches what a terminal shows. Order is preserved. Persistent shells stay simple. | A plugin needs separated streams |
| A3 | A persistent shell that times out is stopped by signalling its whole process group and then **reset**. The model is told that cwd and env were lost. | A non-interactive bash without a PTY has no reliable job control, so you cannot kill just the foreground job | A PTY-based executor arrives |
| A4 | Requests are logged as **hash + recipe** (message ids, params, encoder version, body sha256). Full bodies are not stored. Making that configurable waits for a concrete use case. | Full bodies grow O(n²) with conversation length. The hash still proves byte-exactness. | Re-encoding verification ever fails in practice, or debugging needs raw bodies |
| A5 | The system prompt is built once per session: at start, at resume, and on `/reload`. It is never rebuilt per turn. | Provider prompt caching. Behavior stays stable. | A plugin needs per-turn dynamic prompt content. That must go into tool results or user messages instead. |
| A6 | Runtime stack: tokio, reqwest (rustls), serde/serde_json, lexopt, ratatui + crossterm, tracing + tracing-opentelemetry (OTLP/gRPC via tonic), sha2, nix (signals, process groups, `flock`), axum (test mock server only). Session ids are ULIDs encoded in-tree rather than through a crate. | Mainstream and maintained. Fits a static musl build. | |
| A7 | Decided 2026-12-09: config is layered JSON, `~/.servo/config.json` plus `.servo.json` files up to the git root. Security-sensitive keys are user-only (see Configuration). | Project config is useful without a trust prompt as long as it cannot redirect secrets, telemetry, or sandboxing | A project needs a user-only key, which calls for the M1 trust prompt |
| A8 | Session storage is plain files: no SQLite, no index file | Listing ≤1k sessions by reading `meta.json` files is fast enough. Recovery stays trivial. | `servo session ls` p95 exceeds 200ms |
| A9 | The token count for the prompt budget is estimated as `bytes / 4`. It is recalibrated per provider from the `usage.prompt_tokens` of the first request. | Avoids bundling tokenizers. The budget is soft anyway. | Estimates are off by more than 20% after calibration |

## System Context

```mermaid
flowchart LR
  U[Owner] -->|keys| TUI[servo TUI<br/>plugin]
  U -->|servo run| RUN[headless runner]
  H[Harbor / scripts] -->|servo run --events jsonl| RUN
  DESK[Desktop app M2] -->|servo serve --stdio<br/>JSON-RPC| SERVE[serve frontend M2]
  TUI --> CORE
  RUN --> CORE
  SERVE --> CORE
  subgraph proc[one servo process per session]
    CORE[servo-core<br/>loop + session + registry]
  end
  CORE -->|HTTPS SSE| LLM[(OpenAI-compatible<br/>Chat Completions)]
  CORE -->|spawn via executor| BASH[bash processes]
  BASH -->|hosted commands<br/>Unix socket| CORE
  CORE -->|OTLP, optional| OTEL[(trace backend)]
  CORE --> FS[(~/.servo/sessions)]
```

- **Upstream:** the owner through a frontend; scripts and Harbor through `servo run`; the desktop app in M2.
- **Downstream:** the model endpoint, the local shell, the filesystem, and an optional OTLP collector.
- **Trust boundaries:**
  - Model output is untrusted and executes as bash. M0 has no sandbox; M1 adds one.
  - Commands that bash runs can call back into the session over the dispatcher socket, authenticated by a per-session token.
  - Compiled-in plugins are fully trusted.

## Architecture

### Workspace and crates

| Path | Crate | License | Role | Depends on |
|---|---|---|---|---|
| `sdk/protocol` | `servo-protocol` | MIT | Serializable types: events, messages, content parts, JSON-RPC envelopes, dispatcher and `serve` methods. No I/O. | serde |
| `sdk/plugin-api` | `servo-plugin-api` | MIT | `Plugin` trait, `Registry`, the `Command`/`Hook`/`Provider`/`Executor`/`ContextPolicy`/`Frontend`/`SlashCommand` traits, and the `SessionHandle` and `SessionManager` traits | servo-protocol |
| `core` | `servo-core` | FSL | Agent loop, session manager, event store, prompt builder, command registry + dispatcher server, shell manager, built-in `chat-completions` provider, built-in `none` executor, retry, tracing | api, protocol |
| `plugins/tui` | `servo-tui` | FSL | `tui` frontend plugin (ratatui) | api |
| `plugins/jobs` | `servo-plugin-jobs` | FSL | `job` command | api |
| `testing/fixture-plugin` | `servo-fixture-plugin` | FSL | Test-only plugin that installs a hosted command. Behind the `servo-cli` `fixtures` feature, so no released binary carries it | api |
| `cli` | `servo-cli` | FSL | `servo` binary: composition root, arg parsing, headless runner, shim-client mode | core, all plugins |
| `testing/testkit` | `servo-testkit` | FSL | In-process fakes: scripted provider, fake executor, event-log builders and fold helpers | core, api, protocol |
| `testing/e2e` | `servo-e2e` | FSL | Scenario-driven mock Chat Completions server (axum, SSE), real-binary end-to-end tests, and scenario files | testkit |
| `evals/benchmark` | `servo-bench` | FSL | Python Harbor agent adapter and the task subset list | — |

Crates use `servo-*` names internally and stay unpublished in M0. Publishing needs a prefix because `servo` belongs to Mozilla on crates.io (see Open Questions).

Dependency rule: plugins depend only on `servo-plugin-api` and `servo-protocol`, never on `servo-core`. `task deps:rule` enforces this by parsing each plugin manifest. It keeps the plugin boundary honest and the MIT crates self-contained.

### Process model

One servo process per session ([ADR-0005](adr/0005-process-per-session.md)). The process contains:

```mermaid
flowchart TB
  subgraph servo process
    FE[Frontend<br/>tui / headless / serve] -->|SessionHandle| SM[SessionManager]
    SM --> S[Session actor<br/>tokio task]
    S --> LOOP[Agent loop]
    LOOP --> PB[Prompt builder]
    LOOP --> PROV[Provider]
    LOOP --> HK[Hook chain]
    LOOP --> SH[Shell manager]
    SH --> EX[Executor]
    S --> ES[Event store<br/>events.jsonl + blobs]
    S --> BC[(broadcast: events)]
    DS[Dispatcher server<br/>Unix socket] --> CR[Command registry]
    CR --> CMDS[Hosted commands]
    CMDS -->|SessionHandle| SM
  end
```

- Each session is a tokio task owning its state; the session actor (`core/src/actor.rs`). All mutation goes through its mailbox (`send`, `ask`, `interrupt`, `set_model`, `end`). The task owns the `Session` for as long as any handle on it exists, which is what lets a handle be `Send + Sync` without a mutex over a session the running turn is inside of.
  - A `send` while a turn runs queues and returns, so a person can type ahead; the queue drains one turn at a time.
  - `set_model` waits for the turn to end, because switching mid-turn would change the model under a request already sent.
  - An `ask` is answered by the turn it starts: its answer when the turn finished, its error when it did not. A turn that failed after the model had already said something is a failed turn, so the text it stopped at is not handed back as an answer the asker could take for one.
  - `interrupt` cancels the turn in flight and is a no-op when nothing is running, so a cancel key lands the same way whatever the session was doing.
  - `end` cancels the turn too: a frontend closing a session is not asking for its answer. Ending also stops the plugin commands still running and shuts the children down first, because a child left behind is a `session_end` hook that never ran, and a command left behind outlives the log its result would be written to.
  - An `end` that arrives while a turn is finishing is answered before the turns already queued: a frontend that closed the session is not asking to start another one, so the queue is dropped rather than run. A close deferred behind the turn that is running marks the session over before that turn's last idle count is released, so a `wait_idle` woken by the release is told the session ended instead of being handed the turn the close was waiting for. A close still in the mailbox when the turn finishes counts the same way: the turn's completion and the close can be ready at the same moment, and the one that ends the session is not whichever the loop happened to read first.
  - An unwind on the way through a turn — a plugin's provider panicking, say — is caught at the loop boundary and ends the session as `error`, so the teardown below runs rather than the task dying with its children still working. The turn the unwind was inside is finished first, as `error` with the calls its last reply announced answered, because the turn is what the loop outside it no longer knows: left open, a later resume would read it as a person interrupting the session and invent the results. The calls are the ones the log was handed, not the ones the transcript holds: a sink that panicked on the `model.response` it was given unwinds between the commit and the transcript entry, so the reply is carried from before that commit rather than read back out of a transcript that never got it. That reply's calls are answered whatever the transcript holds, because the results in it belong to the reply before it: a provider may reuse a call id, and the old result for that id already answered the old call. The same reasoning fixes which side of a commit the state moves on. The open turn is set before `turn.started` is committed and cleared before `turn.finished` is, so a sink that records either and then panics leaves the turn on the side that matches the log: opened, it is closed here as `error`; closed, it is not closed a second time and turned from what it was into an error. A `tool.finished` is in the transcript before it is committed, so the result the log has is one the transcript has too, and the abandonment does not synthesize a second for the same call. Finishing it starts by settling the command records the turn's call wrote, the way a resume settles a servo that was killed: unwinding drops the turn's future, and a dropped child handle does not stop the group it started, so a command that was running would otherwise go on writing to the workspace while the session said the turn was over. A record that will not settle emits `warning{code: commands.left-running}` rather than closing quietly over a command that may still be running. A panic that escapes the teardown itself is still covered by the guard that releases the frontend's stream and its waiters.
  - A close before the first turn has nothing to tear down: no `session_end` hook ran, and the dispatcher the session's commands run on is left listening, so a session that was closed before it started can still be used.
  - The task ends when the last handle goes. A turn still running at that moment is cancelled instead of run to completion: nobody is left to read the answer, and the alternative is a session that outlives every reference to it.
  - `snapshot` folds the events already committed rather than reading the session, for the same reason: the session belongs to the turn.
- Events fan out on a `tokio::sync::broadcast` channel to frontends, plugins, and the tracing exporter, in this order: the log write, then the committed-event record and the broadcast, then the sink that draws. A frontend therefore never sees an event the log does not have, and one that refuses an event it is handed, or unwinds on it, costs the drawing rather than the event: the record and both ways of reading it back still have it, and a subscriber that names the last `seq` it saw is replayed everything committed since before the live tail starts — so a surface that was away learns how much it missed instead of losing it. A subscriber that falls further behind than the buffer holds is replayed the committed events it lost — never one at or before the cursor it named, which the replay already answered — and told only the remainder as dropped, because a delta has no log to come back from and saying nothing was lost when a delta was is the one answer that cannot be right. A refusal is not the log's failure either: only the durable write can fail a commit, because the emitter latches the first error it is handed, so a frontend whose writer is gone would otherwise stop the session recording its own end. An unwind still ends the session, and the fanout lets go of the sink before re-raising: the teardown that follows a caught unwind writes through the same fanout — the results for the calls the abandoned turn announced, then the turn's own finish — and those writes are outside the guard the turn's unwind was caught in, so a sink still installed there would panic again and take the task, the children it spawned and the session's end hooks with it. `Fanout::release` drops the forward sink for the same reason the log goes with it: a surface that still holds a handle must not keep a writer, or whatever it flushes on the way out, alive past the session that drew through it.
- Child sessions (subagents, `/btw`, forks) are more session actors in the **same** process. They have their own event logs under the parent's session directory (see Data).
- The dispatcher server is one Unix socket per process. Each request names its session through the token, so child sessions get their own token. Shutting it down stops the listener first, then the commands it started, and removes the socket only once they are quiet, so a command a frontend asked for is never killed after the log it reports to has gone.
  - Admission and the record of what is running are one decision: an invocation claims its place before its `command.invoked` is written and before its task is spawned, under the same lock a shutdown closes the door with. An invocation that arrives after the door has closed is refused rather than admitted, so a wait that finds nothing running is not one an invocation can slip in behind and outlive the session.
  - A command that will not stop is reported, not passed over: the wait has a 5s grace period for a plugin blocking its own thread, and a shutdown that outlasts it returns the count of invocations that never recorded a completion. The session's teardown carries that failure to `close()`, so a session whose log was cut short does not close as though it were whole.
  - Invocations run on a runtime of their own, because the session's is the one supervising its close: the deadline above and the watcher that answers Ctrl-C are futures on it, and a command that blocks its thread would stop them being polled at all. A session a command starts is not driven there. The child's driver, and the dispatcher supervising it, are spawned back on the runtime the process's registry of children was made on, which is the frontend's — a child left on the invocation runtime would be starved by the blocking command that started it, and the parent's shutdown would wait on a driver nothing polls.

### Agent loop

The loop is fixed ([ADR-0003](adr/0003-fixed-loop-drivable-sessions.md)). Plugins change behavior only through hooks, the context policy, the provider, the executor, and commands.

```text
on session start (the first send, since a hook is async and a constructor is not):
  hooks.session_start
  emit session.created               (by whoever created the session)
on user input:
  hooks.turn_start(messages)      -> Continue | Stop(reason)
  hooks.user_message(&mut input)  -> Continue | Stop(reason)
    (Stop at either point commits no user.message: the turn gets turn.started and
     turn.finished{stopped, stopped_by}, and the model is never asked)
  emit user.message
  emit turn.started
  turn:
    messages = context_policy.view(conversation)
    req = ModelRequest{ system_prompt, messages, tools:[bash], params }
    hooks.model_request(&mut req)  -> Continue | Stop(reason)
    wire = provider.encode(req); emit model.request{hash, recipe}
    resp = retry(provider.send(wire)) streaming deltas to broadcast (not persisted)
    hooks.model_response(&resp)     (read-only, before the reply is committed)
    emit model.response{text, tool_calls, usage, raw_blob}
    (a reply that breaks off commits the text it did produce, then fails the turn)
    if resp.tool_calls is empty: emit turn.finished(completed); return
    for call in resp.tool_calls (sequential, in order):
      args = parse(call)          -> on error: tool result "invalid arguments: …"
      hooks.tool_before(&mut call) -> Continue | Deny(reason)
        (Deny => emit tool.vetoed; no tool.started, nothing runs, and the result the
         model reads is "denied by <plugin>: <reason>")
      emit tool.started
      out = shell_manager.run(args, cancel), streaming to broadcast (tool.output)
      hooks.tool_after(&mut out)
      emit tool.finished(out)     -> becomes the tool result message
    goto turn
on session end (the frontend's call, once, only if the session started):
  children.shutdown()   (each child's session_end hooks, between turns)
  stop_commands()       (plugin invocations still open record command.finished)
  hooks.session_end(reason)
on interrupt (Ctrl-C / SessionHandle::interrupt):
  cancel token fires: HTTP stream aborted, running command's process group signalled
  partial assistant text kept (marked interrupted); incomplete tool calls dropped
  complete-but-unexecuted tool calls get synthesized results "interrupted by user"
  emit turn.finished(interrupted)
```

- The loop has **no caps in M0**. Caps (turns, tokens, cost) are an M1 plugin that uses `turn_start` and `model_request` to return `Stop`.
- A text-only reply ends the turn, as in FreeHand. There is no "are you done?" nudge.
- A command's output reaches the frontend while it runs, as transient `tool.output` events, and never enters the log: `tool.finished` already carries the whole output, so recording each piece would write the same text twice. Pieces are coalesced by the shell — held for up to 50ms or until 16 KiB, whichever comes first — so a command that writes fast does not flood a frontend and one that writes slowly still shows what it wrote. A character split across two reads is held until it is whole rather than drawn as a replacement mark, and bytes that never become one are replaced when the call ends. A frontend that misses pieces loses nothing that matters: the tail is in `tool.finished`. Output a stopped command writes on its way out — a trap that cleans up and runs out the whole grace period — is read while the stop runs rather than after it, so the last thing a command says is drawn when it says it and not when the call already has its answer.
- `finish_reason == "length"` with no tool calls ends the turn with a warning event. Continuation is the model's or the user's choice.

### Bash tool

The only tool the model sees ([ADR-0001](adr/0001-single-bash-tool-progressive-disclosure.md)).

```json
{
  "type": "function",
  "function": {
    "name": "bash",
    "description": "Run a bash command and return its combined stdout and stderr, then the exit code. …",
    "parameters": {
      "type": "object",
      "properties": {
        "command":     { "type": "string", "description": "Bash command to run." },
        "description": { "type": "string", "description": "Required. One plain sentence, in the user's language, saying what this command does…" },
        "timeout":     { "type": "integer", "description": "Seconds before the command is killed. Default 120." },
        "dir":         { "type": "string", "description": "Directory to run in. `/x` is absolute, `~` is your home, anything else is appended to the cwd." },
        "session":     { "type": "string", "description": "Name of a persistent shell. Omit for a fresh process." }
      },
      "required": ["command", "description"]
    }
  }
}
```

`description` is required: a person reads it instead of the command, so it is also the one arg recorded in `tool.started` and shown by a frontend. A missing one is a model error, not a default, because a label the model did not write says nothing about what it is doing.

The timeout argument is `timeout`, not `timeout_s`: the unit belongs in the description, where it costs nothing and is read by the model, rather than in a name the model has to decode. The `tool.started` event records it as `timeout_s`, matching the config keys that also name their unit.

The bash tool's mechanics — one fresh process per call, `timeout`, truncation and the full-output path, detaching a long job — live in the tool description, not the system prompt. The model reads the tool definition when it decides how to call the tool, and the prompt stops paying for what that definition already says.

`dir` is a bet to measure, not a settled feature: it costs about 57 tokens of schema and one more way to name a path the model can get wrong. The first benchmark run records how often it is used on tasks that need a second directory, and whether dropping it changes the pass rate. If a `cd` in the command or a plain absolute path does the same job, `dir` is deleted before the tool surface is frozen.

`session` ships with the shell manager. Until then the tool schema omits it: a parameter that always errors would teach the model something false.

**Semantics**

| Concern | Behavior |
|---|---|
| Fresh call (no `session`) | `bash -c <command>` in a new process group. The cwd is the session's workspace root, unless `dir` names another one. stdin is `/dev/null`. stdout and stderr are merged into one pipe. |
| Persistent call (`session: "x"`) | The first use spawns `bash --noprofile --norc` in a new process group with merged output. Each call writes `{ <command>\n} </dev/null; printf '\n\x1e%s %d %s\n' "$NONCE" "$?" "$PWD"` and reads until the sentinel line with the per-call nonce. The result header reports the shell's cwd. |
| Shells per session | At most 8 named shells. The 9th name gets an error listing the open shells. A `shell` builtin is not offered. Shells die with the session. |
| Timeout | `timeout` is clamped to `[1, bash.max_timeout_s]` (default max 3600). On expiry: SIGINT to the process group, a 2s grace period, then SIGKILL. A persistent shell that does not return its sentinel within the grace period is reset (A3). |
| `dir` | Resolved once, before spawn: a value starting with `/` is used as given, `~` and `~/…` expand to the user's home directory, anything else is joined onto the session cwd, and `~user` is left literal. Expansion makes the result depend on `$HOME`, which is acceptable because `tool.finished.cwd` records the path that was actually used. The path must exist and be a directory, otherwise the call fails without running anything, so a typo cannot quietly run in the wrong place. |
| Detached children | A call completes when the `bash` process exits (fresh) or the sentinel arrives (persistent). It does **not** wait for pipe EOF. Output is drained for 100ms, then the reader detaches, so `cmd &` does not hang the call. |
| Output | Bytes are decoded as UTF-8 lossily. Output with more than 1% NUL or invalid bytes is classed as binary and replaced by `[binary output, N bytes]`. |
| Truncation | The inline limit is 16 KiB **or** 400 lines, whichever comes first. Truncated output keeps a 40% head and a 60% tail. The marker is `[… N lines / M bytes omitted; full output: <path>]`. The full output is written to `<session>/outputs/<call_id>.txt`, a path the model can read with bash. The counts in the marker are the command's own totals, not what survived the limit. When the full output cannot be stored, the same marker carries the reason instead of a path (`[… N lines / M bytes omitted; full output could not be saved: <error>]`, or the same suffix on `[binary output, N bytes…]`): the command still ran and still exits as it did, and the model is told the full text is gone rather than being pointed at a file that is not there. |
| Environment | The user's environment, minus every variable named by a provider `api_key_env` and minus `bash.env_strip`. Plus `SERVO_SESSION_ID`, `SERVO_SOCKET`, `SERVO_TOKEN`, `PAGER=cat`, `GIT_PAGER=cat`, and `TERM=dumb`. The session `bin/` directory is prepended to `PATH`. |
| Several calls in one reply | Run sequentially in the order given. If one fails, the rest still run. |
| Result format | First line `exit=<code>[ signal=<sig>][ timeout][ shell=<name> cwd=<path>] <duration>`, then the output. |

These rows are two jobs, deliberately. The shell manager owns everything about a
single call — spawn, the clamp, the process-group kill, the drain, decoding,
truncation, the header — so no executor can change how a command looks to the model.
The session supplies what a call inherits: `SERVO_SESSION_ID`, `SERVO_SOCKET`,
`SERVO_TOKEN`, the `bin/` entry on `PATH`, and the `outputs/` directory the
truncation marker points at. Until sessions exist, a truncated result's marker stops
after the counts, and the parts of the table that need a session — the persistent
shell behind `session: "x"`, and the `shell=` and `cwd=` fields of the header — are
not implemented.

### Commands and progressive disclosure

A command is the unit of model-facing capability. Plugins register `CommandSpec { name, summary, help, kind }`:

- **summary**: one line in the prompt index, ≤60 words (soft cap, warned). It says *when* to use the command, in the style of a skill description.
- **help**: full usage text. The core answers `<name> --help` and `<name> -h` from it with no plugin code involved.
- **kind**:
  - `Hosted`: the command is implemented in-process. The core creates `<session>/bin/<name>` as a symlink to the running `servo` executable. When invoked, the binary sees `argv[0] = <name>` and runs in **shim-client mode**: blocking std I/O and no tokio. It connects to `SERVO_SOCKET`, sends `command.invoke`, streams output, and exits with the returned code. Wire format: [protocols.md](tech/protocols.md#dispatcher-protocol).
  - `External { path }`: an existing executable, symlinked into `bin/` as-is. The plugin contributes only the index line and help. For example, a plugin can make `gh` discoverable with curated guidance.

Rules:
- **Duplicate names** across plugins are a startup error that names both plugins.
- A command name that shadows a program on the user's `PATH` logs a warning at startup. The plugin command wins inside sessions.
- `servo` is the one name a command cannot take: the session's `PATH` puts every command ahead of the harness binary, so a plugin shim named `servo` would shadow the CLI rather than exist beside it. The load refuses it.
- Names match `^[a-z][a-z0-9-]{1,31}$`.
- Index order is plugin priority, then name. The index is rendered into the system prompt under a `Commands` heading as `- <name>: <summary>`.

MCP tools and `@tool` functions (M1) are adapted into commands, one command per MCP server with tools as subcommands, so the index grows per server, not per tool. See [plugin-system.md](tech/plugin-system.md#adapters-m1).

### System prompt

Built by the prompt builder from ordered **prompt contributions**, each tagged `<plugin>.<id>` for the budget breakdown. The rendered result for a session with commands is the draft below. It is descriptive and states no rules.

```text
You are servo, a helpful coding agent.

Environment:
- os: {os}
- arch: {arch}
- cwd: {workspace_root}
- date: {date}
- shell: bash

The commands below are installed on PATH for this session. Run `<name> --help`
before first use.

{command_index}

When the task is complete, reply with an overview summary of what you did.
```

Three contributions produce it, and the split is what lets a plugin place its own block:

- `core.base` — the opening and the `Environment:` list. Order 0.
- `core.index` — the command section, heading included. Order 100, so a plugin block at a lower order renders between the base prompt and the index and one at a higher order renders just before the closing line. The index sorts at `i32::MAX` priority within its order, so a block that asks for 100 still renders above it.
- The closing line is written by the builder after every contribution and counted toward `core.base`, so the per-contribution byte counts add up to the prompt's size exactly. Each contribution's token count is its own `bytes / 4`, which is an estimate per block rather than a share of the total, so the counts do not sum to `total_tokens`.

- The base prompt says nothing about how `bash` works. The tool description carries that, so it is written once, next to the schema it applies to. A one-line introduction is a deliberate bet: how the model behaves is a benchmark question, not a wording question, and the top line is the cheapest thing to tune later.
- Environment fields are one per line so a reader — the model included — can diff them, and so a long checkout path costs one line rather than wrapping the whole block.
- The `session` clause appears in the tool description once persistent shells ship. Until then the tool schema has no `session` field, so no prompt or description names a parameter that would silently do nothing.
- The index section is omitted entirely when no plugin contributes a command, headings included. M0's default build has no commands: `bash` is the only model-facing capability.
- `inspect --system-prompt --json` reports those contributions by tag, and lists the same command index as `commands[]`, which is what a test reads to check that a plugin's command reached the model.

The plugin-system spec owns the ordering rule, the duplicate-name and reserved-name errors, the builtin-name warning, and the contribution trait.
- Budget:
  - Base contribution: ≤400 tokens (checked by `servo session inspect --system-prompt --json` in `task verify`).
  - Base plus index plus contributions: the soft budget `prompt.soft_budget_tokens` (default 2000). Exceeding it warns at startup and in `servo session inspect --system-prompt`, listing the top contributors.
- `servo session inspect --system-prompt` and `/system-prompt` (F3's UI, F5's command) print the exact rendered prompt and tool schema, with per-contribution size estimates.

### Providers

The core ships one provider, `chat-completions`: the OpenAI-compatible `/v1/chat/completions` wire format, `messages[]` plus `tools[]` with SSE streaming. OpenAI, OpenRouter, LiteLLM, vLLM, Ollama, Azure, and GitHub Models all speak it ([ADR-0004](adr/0004-chat-completions-only-core.md)). Other providers are plugins implementing the same trait. A configured endpoint (`providers.<name>`, see [Configuration](#configuration)) names its implementation through `api`, and one implementation can serve many endpoints:

```rust
#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> &str;
    /// Deterministic: same request + encoder_version => identical bytes.
    fn encode(&self, req: &ModelRequest) -> Result<WireRequest>;
    fn encoder_version(&self) -> u32;
    async fn send(&self, wire: WireRequest, cancel: CancellationToken)
        -> Result<BoxStream<'static, Result<ModelDelta>>>;
}
```

Every async trait method in `servo-plugin-api` is written as `async fn` under `#[async_trait]`. A plugin author writes the obvious signature and the macro does the boxing; a hand-rolled `BoxFuture` return made each implementation pin its own future and read as a lifetime puzzle in the spec.

- `encode` must be deterministic. Structs serialize in field order and `HashMap` is forbidden in wire types, so the stored hash can be checked by re-encoding.
- **A failure names what it was talking to.** A non-2xx answer records the URL it earned alongside the excerpt of the body, because a status alone does not say whether the host, the path, or the model was wrong — and a 404 is almost always the path. A transport failure keeps the client's own message, which already carries the URL.
- **Headers are transport, not encoded content.** The encoder sets `authorization`, `content-type`, and `accept`, and an endpoint may add more from `providers.<name>.headers`; none of them enter `encode`'s bytes, so the stored body hash stays verifiable and a header can never change what the transcript records. Names and values are checked when the provider is built at startup, so a malformed one fails there instead of on the first request.
- **Retry** (core, wrapping `send`):
  - Retries on connect/timeout errors and HTTP 408, 409, 429, 5xx, and 529.
  - Backoff is exponential: base 1s, factor 2, full jitter, at most 60s per wait, at most 6 attempts. `Retry-After` is honored.
  - A failure before the first delta reaches the loop retries the whole request. After that the turn fails instead: the transcript already holds text a retry would repeat, so the provider reports it as a non-retryable error ("the reply broke off"). Text counts as sent once it is queued for the screen, not only once it has been drawn, so a read that carries one whole event and breaks off in the next one is already past the point of no return.
  - **Deltas are display-only; the text they spell out is not.** Broadcast deltas are never persisted, because a partial word is not a record of anything. When the reply breaks off, the loop commits the text it did accumulate as one `model.response` before the turn ends with an error: the unfinished tool calls in it are not executed, `finish` reason is `error` rather than `stop` (the reply did not stop, so recording a stop would describe a turn that ended normally), and a resume shows exactly what the model had said. Without that commit a resume would show a turn that produced nothing, which is not what happened.
- **Malformed tool call:** if the arguments JSON is invalid or `command` is missing, the model gets a tool result `invalid arguments: <serde error>` and the turn continues.
- **Streaming is the default.** The provider sends `stream: true` and reads the reply as it arrives, decoding each SSE event into the same deltas a whole body produces — text, one delta per tool call, then `finish` — so the loop cannot tell which mode produced them. It also sends `stream_options.include_usage` so the token counts still arrive, in the final chunk. `--no-stream` (and the evals) send `stream: false` and decode the one body at once. The encoder decides `stream`, so a hook or an endpoint's `extra_body` cannot turn it on or off by accident; the flag travels in `params`, which is also where the record of what was sent keeps it.
- A streamed reply states `finish_reason` in one chunk and its usage in a later one, so `finish` is held back until the stream ends and is emitted once with both.
- A single request times out after 600s of wall clock, covering the whole stream, surfacing as a timeout (and so a retry only if no delta arrived).
- **The model can change mid-session.** A switch resolves the new name against the same config the run started with, builds the provider for the endpoint it lands on, and commits `model.changed{provider, model, api}` before the next turn asks anything; the provider is replaced between turns, never during one, so the reply a turn is waiting on is finished by the encoder that was asked for it. A name that does not resolve, or an endpoint whose key is not set, fails the switch and leaves the session on the model it was using: nothing is committed until the new provider exists. Asking for the model already in use commits nothing. The last `model.changed` in the log is the session's model, so `meta.json`, `session ls`, and a resume all read the switch rather than the model the run began with.

### Executors and sandboxing

An executor is the spawn primitive. The shell manager implements fresh, persistent, and job semantics on top of it, so the sandbox applies uniformly ([ADR-0007](adr/0007-sandbox-as-pluggable-executor.md)).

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

- `guard` and `reap` are the same fact from both ends: the record of a live command's process group, and what to do with one left behind. They live on the executor because the process group is the executor's, and an executor that cannot have children outlive it leaves both at their defaults, which cost nothing ([ADR-0008](adr/0008-reconcile-an-orphaned-command.md)). `guard` creates the record owner-only (`0600`). `reap` decides from membership, not leader liveness: it lists the group's members, treats a group with no live member (a zombie runs nothing) as `Gone`, and returns `Unverified` without signalling when `ps` cannot answer within a second, when the recorded leader is no longer among the live members, or when the leader's start time falls outside the asymmetric window of 5s before to 1s after the record. A verified group is sent `SIGKILL`, and `Stopped` is reported only after membership is confirmed empty within a bounded wait that covers the wait as a whole rather than each `ps` call, so a stalled process table costs the resume about two seconds and no more; a group that survives the signal, and a group whose signal cannot be delivered, are `Unverified` and their records are kept. Its name is reserved first, by creating the file exclusively and skipping a taken name for the next ordinal, so a recycled pid can never write into a record an older group still owns; the record is then written as the first thing after `spawn` returns, before any output is read and before stdin is written, because until it exists a killed servo has no way to find the group; that window cannot be closed without a supervisor process, so it is kept to a single write and nothing else. A record that cannot be written is fatal for the call: the child is signalled and waited on, and the call fails saying the command was launched and stopped but may already have had effects, rather than leaving it running unrecorded or telling a model to run it again. With no `run/` directory configured nothing is recorded and nothing fails.

- `sandbox.mode` in config names the executor. Each mode is an executor with the same id:
  - `none` (M0, the default): no sandbox. `tokio::process::Command` with `process_group(0)` and `killpg` for signals.
  - `seatbelt` (M1): described below.
  - `docker` (M3): the loop stays on the host and bash runs in a container.
- In M1 the `seatbelt` plugin wraps spawns in `sandbox-exec` with a generated profile. The policy follows Codex's workspace-write model:
  - Writes are allowed to the workspace, `$TMPDIR`, and the session directory.
  - Reads are allowed everywhere except a deny list (`~/.ssh`, keychains, `~/.servo/config.json`).
  - Network is off.
  - Unix-socket connections are allowed only to `SERVO_SOCKET`.
- **Escalation on denial** is a `tool_after` hook. It detects sandbox denials and asks the user, through the session's approval request API, to rerun that one command with the `none` executor. In headless mode, approval follows `--approve never|always` (default `never`).

### Plugin system

Detailed in [tech/plugin-system.md](tech/plugin-system.md). In summary:

- `trait Plugin { fn manifest(&self) -> Manifest; fn register(&self, reg: &mut Registry, cfg: &PluginConfig) -> Result<()>; }`
- Plugins are compiled in and listed in `servo-cli`'s composition root ([ADR-0002](adr/0002-compile-time-plugins-then-jsonrpc.md)). Each gets a `plugin.<id>` config object. A plugin is enabled unless `plugin.<id>.disabled` is `true`; a build marks the plugins it cannot start without (`core`, and the surface it runs) and setting `disabled` for one of those is an error.
- Registry contributions: commands, hooks, slash commands, prompt contributions, providers, executors, context policies, frontends.
- Hook points are `session_start`, `session_end`, `turn_start`, `user_message`, `model_request`, `model_response`, `tool_before`, and `tool_after`.
  - Hooks run in ascending priority, then plugin id.
  - Hooks return `Continue`, `Stop` (turn-level points), or `Deny` (`tool_before`). The first `Stop`/`Deny` wins.
  - A hook that errors, panics, times out, or answers something its point does not allow disables that plugin's hooks **for the session** and emits one `plugin.error{plugin, point, message}`. A hook timeout defaults to 5s (`plugin.<id>.hook_timeout_s`).
- **Required capabilities** are checked at startup, with errors that name the candidate plugins:
  - a `Provider` implementation matching the resolved provider's `api`
  - exactly one executor matching `sandbox.mode`
  - for bare `servo`, the `tui` frontend (disabling the `tui` plugin makes bare `servo` an error; `servo run` still works)

### Session API

The `SessionHandle` trait is the only way to drive a session. The TUI, the headless runner, `serve` (M2), and plugins all use it ([ADR-0003](adr/0003-fixed-loop-drivable-sessions.md)).

The trait has two halves: what a command in a session asks for (`spawn`, `ask`), and what a
frontend drives with (`send`, `subscribe`, `snapshot`, `interrupt`, `wait_idle`, `set_model`).
The signatures and the rules behind them are in
[tech/plugin-system.md](tech/plugin-system.md#session-api); `fork` lands with `/btw` (M1) and
`request_approval` with the escalation hook (M1).

`SessionManager` (`create`, `resume`, `list`, `models`, `close`) is handed to frontends and to
plugins that need top-level sessions. `servo-cli` implements it once, over the same assembly
`servo run` goes through, so a surface and a script cannot open a session differently. `list`
returns the sessions it read together with the diagnostics for the ones it could not, so a
directory left out of a listing is still named by every surface that shows one, not only by
`servo session ls`: narrowing that report to the command that happens to print it would make the
warning a detail of one frontend.

A directory is what ties listing and resuming together: `list` filters by it before its limit,
so a limit of one asks for the newest session *in that directory*, and `resume(Latest, cwd)` is
that same session. Both are ordered by the same thing, the last timestamp in each session's own
log, which is applied before the limit rather than after: a stale `meta.json` sorts its session
below one it outranks, so ordering by the cache and truncating would name a different session than
the resume that follows. A resume id whose prefix names more than one session is refused instead of
resolved to the first match. The manager records the directory it was given in the only spelling
the store can match: the absolute, UTF-8 form `assemble` writes for `servo run`. A directory that
cannot be read that way is an error and never a dropped filter, which would list every workspace
instead of the one asked for.

How later features map onto the API (validation of "zero loop changes"):

| Feature | Mechanism |
|---|---|
| Subagents (M1) | `agent` command → `spawn_child(ChildSpec{ prompt, model?, commands filter, ephemeral:false })` → `wait_idle` → print the final message |
| `/btw` (M1) | slash command → `fork(ForkSpec{ ephemeral:true, tools:false })` → `send(question)` → render → drop |
| Caps (M1) | `turn_start` / `model_request` hooks return `Stop("cap reached: …")` |
| Model-managed context (M1) | `context` command emits `context.edit` events. The `ContextPolicy` applies them in `view()`. |
| Auto-compaction (M2) | `ContextPolicy` plugin with a summarizing child session |
| Dynamic workflows (M3) | Plugin that orchestrates many `spawn_child` sessions |
| Desktop (M2) | `serve` frontend: JSON-RPC over stdio mapped 1:1 to `SessionManager` and `SessionHandle` |

### Frontends

A surface is chosen by id from the plugins the build links. `servo` asks for `tui`, and so does
`servo session resume`; a build without that frontend exits 2 naming the surface and what would
supply it rather than falling back to another one. The search reads the static plugin list, not
the loaded settings, so a config that will not load is reported as a config problem and not as a
missing surface. `servo run` is not a frontend: it is a command line with flags, JSONL output,
and eval exit codes.

- **headless** (in `servo-cli`, always present):
  - `servo run "<task>"` creates a session, sends the task, and waits until idle.
  - The final assistant text goes to stdout. Progress lines go to stderr unless `-q/--quiet`.
  - A tool call is one block on stderr, set off by a blank line: `- <description>`, then `$: <command>` per command line, then `> <output>` per output line. A failed call adds one `!` line saying how it failed (exit code, signal, timeout, interruption); a call that succeeded says nothing beyond its output. Nothing else stands in front of the block.
  - `--events jsonl` writes every event as JSON lines to stdout instead, for Harbor. A line in words — a failure, a warning, a command a killed process left behind — still goes to stderr, so every line on stdout parses.
  - At exit the writer is asked to finish within a second, and waits for room when the queue is full: a last event behind a reader that stopped must not be what the process dies holding.
  - Exit codes: `0` completed, `1` error, `2` usage/config error, `3` interrupted, `4` cap reached (M1).
  - The task can be read from stdin with `-`.
- **headless frontend** (also in `servo-cli`): what a build links when it has no terminal one.
  It opens a session through the manager, sends the task it was given, prints the answer, and
  closes with the reason the turn ended: the same exit codes as `servo run`, so a build without a
  TUI is scriptable in the same way. A resumed session takes the model it was asked for, or the
  one its log recorded. The model asked for reaches the manager with the resume rather than being
  switched after it, because the stored provider is chosen during the resume: a provider that has
  since been removed or lost its key would fail before a later switch could replace it. A turn
  that ends in an error says why before the resume line, since the exit code alone leaves nothing
  to read. A resume that found no session says so; every other reason it failed — a session
  another process holds, a config that would not load — is reported as it is, because
  "nothing to resume" would point at the wrong problem. The store's own refusals are where that
  distinction is drawn: an id that names no session, a directory that was made and never started,
  and a workspace with nothing in it are absences, and every other refusal keeps its own reason.
  - A wait that fails after the turn was sent, which is what a session ended under a provider
    panic looks like, is this run's failure and not a missing surface: it exits 1 with the
    reason and the log's own account of it, rather than exiting 2 with a startup hint.
  - The answer is written to stdout with a write that can fail. A pipe that went away is the
    reader's problem, not the session's: the run still closes, so the log ends the way a resume
    expects, and one line says the answer could not be written.
- **tui** (`servo-tui` plugin):
  - An event-driven ratatui app that renders from the broadcast stream only. It holds no conversation state beyond view state, and redraws on a stream item, a keystroke, or a tick.
  - Components: transcript (Markdown via `pulldown-cmark`, code blocks highlighted with `syntect`), tool blocks (a collapsed preview of the tail of the output, expandable with ctrl-o), status line, and a multi-line input with history at `~/.servo/history`. A tool block's header and summary wrap instead of clipping, and the summary keeps its place beside the description only while the header, the last row and the summary together fit in the row's cells: the exit code and the path to the saved output are the part a clipped row would take. A warning printed into the transcript is wrapped the same way, because the transcript does not scroll sideways.
  - Expanding a block that elided lines reads the command's captured output file back, up to `EXPAND` bytes: the preview stays bounded and the whole output is one keystroke away without holding it all in memory. Whether the block holds the whole output is recorded when the output arrives, not compared against its length: a preview can be longer than the output it previews, and a comparison would then point at a capture whose rest is already on screen — or withhold the path to one that is not.
  - The status line names the model, the state (`ready`, `waiting for the model`, `running <command>`, `stopping`), the last reply's token usage, and the session id. The row is spent in that order of importance from the other end: the session id and the state are served first, and the model and the counts share what is left, kept whole or dropped. A row too narrow for all of it loses the counts before the model and the model before the state, because the id is what a person types to come back.
  - Warnings the manager returned when it opened the session are printed in the transcript, because the manager never prints: a repaired log or a skipped record is only visible if the surface says so.
  - Enter sends the turn and Shift-Enter (or ctrl-j) starts a new line; Up and Down walk `~/.servo/history` at the input's first and last line, and move within the line otherwise.
  - A history write takes the lock next to the file without waiting, because it runs on the thread that draws: a send that meets another session's write keeps its prompt owed rather than freezing a frame. What is owed is written when the surface next goes idle and again on the way out, since a prompt typed into a session that then closed would otherwise be recalled by nothing. An owed prompt is written at the newest position, because sending it again made it newer than anything the file holds; leaving the file's copy where it was would recall it from a send that never reached disk. A `/new` or `/resume` carries the history into the app it puts up rather than loading a fresh one, so a prompt the file has not taken is still recalled after the switch.

  - The transcript is a list of rows, not a distance from the end: a reader who paged up keeps the rows they are reading while a turn streams past them, and only a view at the bottom follows what arrives. A redraw builds the lines for the blocks that changed rather than for the whole transcript, because a turn streams into one block and a long session is many.
  - The surface watches the session go idle as it drains the stream, so a turn whose finish event it will never see — a latched log write silences the event and the actor's warning about it — still ends visibly instead of leaving the prompt waiting on a turn that is already over. Whatever the stream already holds is folded before that wait is settled and before the surface finishes, because an item delivered late would otherwise re-arm a wait that is over. The drain ends at the event that closes the turn — it is written after everything the turn did, so folding only what a stream happens to answer with would leave a `tool.finished` behind and the settle would mark that command stopped though it succeeded — and a stream that answers nothing ready while items are still queued is read again rather than believed, with a short quiet and a two-second cap standing in for a turn whose closing event a latched log write never delivers. A turn that ended without saying so settles what it left open: the streaming reply is closed, a command still marked running is marked stopped rather than successful, and the queued prompt is dropped. A command the manager reaped is a note in the transcript saying what became of it, so a command that was stopped or could not be checked is not left looking like one that finished.
  - The terminal is put into keyboard enhancement mode when it supports it, and the mode is dropped on the way out and from the panic hook, so Shift-Enter is distinguishable from Enter without leaving the shell in a mode it does not expect.
  - Ctrl-C or Esc during a turn calls `interrupt()`. Ctrl-C with text on the line clears it; Ctrl-C at an idle empty prompt exits.
  - On the way out it closes the session with the reason the last turn ended — the outcome the session reports for it, which is the one to close on even when the finish never reached the log, with the folded log answering only for a resume that has ended no turn here — and prints `resume with: servo session resume <id>` after restoring the terminal, so the id does not scroll away with the screen. A turn still running when the surface leaves is waited for, and a session that cannot be asked how it ended leaves the turn unreported rather than clean: the close reason and the exit code then say error, because nothing observed that it went well. A turn that ended while a command was being awaited — or that the session answers with the moment it is asked, before the surface decides whether to wait — is read into the transcript before that reason is picked, so the close names the turn that ended last rather than the turn before it.
  - Every frame is timed. When `SERVO_TUI_TRACE` names a file the surface appends one line per frame with the render time and how long it was since the last keystroke and the last stream item; when the variable is unset the same span is a no-op, so nothing is written behind the screen the app owns. The stream item's span starts at the moment the session handed it to the stream, which travels with the item, so the wait between the fanout and the loop is in the number; an item replayed from the log has no such moment and is timed from the fold, a batch folded to build a transcript — at startup or across a switch — is timed from the fold it was drained at, and the drain that reads a turn past the moment it ended folds each item the way the live loop does, so an event that queued behind a command is still timed from when it was handed over. A run that named no trace file builds none of it.
  - A line that opens with `/` is not a turn. The surface routes it to the command the build registered under that name or alias, installs that set once before the loop starts, and runs it against a `FrontendServices` that prints, asks, picks, and switches sessions inside the same loop — so a command's output is a transcript block that is drawn like any other and is never logged. Taking the terminal back from a hook that panicked belongs to the draw rather than to the loop, because a command prints and asks on its own: every frame — the loop's and a command's — reclaims the terminal and clears the blank alternate screen it comes back on before drawing, and an ask keeps servicing that reclaim while it waits for an answer, so a ctrl-c that a cooked-mode terminal would have sent to the process still arrives as the cancellation the prompt offers. A name nothing registered is answered with one line naming `/help`. `/resume` reports a locked session inline instead of failing the surface, and a switch closes the session it replaces once the replacement is up; what the command printed before the switch moved to the new transcript rather than going with the app it was printed in. A command is awaited, so the loop is not reading the session or the keys while it runs: one that cannot finish without an idle session says so and returns instead of blocking, which is why `/model` mid-turn reports that the model changes between turns and leaves Esc to interrupt. An answer to an ask is submitted on a plain Enter; a modified Enter — the shift-enter and alt-enter that start a new line in a turn's prompt — starts a new line in the answer too, since a command may ask for more than one. An ask that is abandoned — Esc or ctrl-c — takes the half-typed answer with it, because the prompt line is the next turn's. A picker lists every row it is given rather than the first screenful: `/resume` can offer more sessions than fit, and a row the surface stopped drawing is a session nobody can reach.
- **serve** (M2): `servo serve --stdio` speaks the protocol in [protocols.md](tech/protocols.md#serve-protocol-m2).

## Data

### Filesystem layout

```text
~/.servo/                         # SERVO_HOME overrides
  config.json
  history                         # TUI input history
  logs/servo.log                  # tracing log, daily rotation, 7 kept
  sessions/<ulid>/
    meta.json                     # id, cwd, title, created_at, updated_at, model, provider, api,
                                  # parent_id, depth, status, servo_version
    events.jsonl                  # append-only event log (authoritative)
    lock                          # flock held by the owning process
    dropped                       # the offset and length of the torn tail the count
                                  # already accounts for, and the running total, until
                                  # a resume records them
    reaped                        # what a resume found running in run/, until it
                                  # records it (ADR-0009)
    blobs/<sha256>                # raw responses, full request bodies (opt-in)
    outputs/<call_id>.txt         # full bash outputs (model-readable); -N suffixed on
                                  # a name collision, never overwritten
    run/<servo_pid>-<ordinal>.guard  # a running command's process group, so a later
                                  # process can stop it (ADR-0008)
    jobs/<job_id>.log             # background job output (jobs plugin)
    bin/                          # command shims, rebuilt at each process start
<runtime_dir>/servo-<uid>/<ulid>.sock   # dispatcher socket, dir 0700, socket 0600
```

- A child session is a sibling of the session that started it, with the same
  layout: `parent_id` and `depth` in its `meta.json` are what make it a child, and
  a session started by a person has no `parent_id` and a `depth` of `0`. Its own
  `session.created` carries both, so the cache rebuilt from the log keeps the
  link: a child whose `meta.json` a crash lost is not read back as a session
  someone started, and it cannot spawn deeper than it was allowed to.
- `runtime_dir` is `$XDG_RUNTIME_DIR` when set, otherwise `$TMPDIR`. It falls back to `/tmp` if the socket path would exceed 100 bytes, which is the macOS `sun_path` limit.
- `meta.json` is a cache rewritten atomically (write temp, rename) on `session.created`, title, status, or model change. It appears when the session gets its identity: a directory whose log holds no `session.created` is not a session, is left out of `session ls`, and is refused by a resume. `open` rebuilds the cache from `events.jsonl` whenever the two differ; a listing reads the cache and never writes it, because it holds no lock. A rebuilt cache reads a last turn that started and never finished as `Active`, so the cache a crash lost says what the cache the log would have produced says. A directory whose log cannot be read at all is left out of the listing with one diagnostic naming it instead of failing the walk, and `servo session ls` prints that diagnostic as a warning on stderr and still exits 0: one corrupt session does not cost the person the others. A log whose size cannot even be read joins that list rather than failing the walk, because a listing that stops at one unreadable directory is a listing the person cannot use to find the others.
- **A session is dated by its log**, not by the cache: `--resume` alone picks the latest session in the directory by the `ts` of the last event in `events.jsonl`, read from the tail of the file, and falls back to the cache's `updated_at` only when the log holds no record it can read. The cache is written on a title or model change as well as on an event, so ordering by it would let a change that happened during an older session outrank the answer that session never gave.
- **A working directory is the session's key**, so it has to be a string: a cwd that is not valid UTF-8 is refused with a message naming the path, because a key that cannot be printed is a session the person could not be shown, and two directories that differ only in bytes no terminal renders would list as one. It also has to be a directory: `canonicalize` succeeds for a regular file, and a session recorded under one is a session no turn can run in. Two spellings of the same directory are one key, because a session started through a symlink is a session in the directory the caller is standing in: `ls` and `resume` compare the strings first and then the resolved paths, so a removed directory still matches the name it was recorded under.
- `servo session ls` never prints a control character from a session: a title, a cwd or a model that holds one has it spelled `\u{7f}`, and the width a column is padded to is the width of what prints, so an escape cannot misalign the table it is in.
- Session directories are `0700` and the files in them `0600`, so under a shared `SERVO_HOME` one user's prompts, commands and output are not readable by another. Each `outputs/<call_id>.txt` spill is created `0600` and with `create_new`, so output that may contain anything is owner-only and an existing path is never reused.

### Event log

- The log has one JSON object per line: `{"seq":N,"ts":"RFC3339","type":"…",…}`. Full schema: [protocols.md](tech/protocols.md#event-schema).
- **Committed events** are appended and `fsync`ed one at a time, before they are broadcast. Streaming deltas are broadcast only, never persisted. The guarantee covers process crash and `kill -9`. It does not cover power loss, because `F_FULLFSYNC` is not used (cost).
- **Single writer:** an exclusive `flock` on `lock`. A second process opening the session gets `SessionLocked{pid}` and does not touch the log. Reading a session another process owns is the request inspector's job in F5.
- **Conversation state** is a pure fold over events (`fold(events) -> SessionSnapshot`). The same fold runs live and on resume, so the two paths cannot diverge.
- **Request recipe** (`model.request`): `provider` (the endpoint name), `api` (the implementation that encoded it), `encoder_version`, `model` (the wire model id), `message_ids`, `params`, `system_prompt_sha256`, `body_sha256`, and `body_len`. The recipe describes the request that was sent, not the one the turn meant to send: a `ModelRequest` hook that rewrote the prompt or the params is what `system_prompt_sha256` and `params` record. `servo session inspect request <session> <seq>` re-encodes and verifies the hash.
- **Response:** the parsed reply is serialized and written to the blob store *before* the `model.response` that cites it is committed, and the event carries the blob reference. A reply that cannot be stored ends the turn with an error rather than leaving a reference nothing resolves.

### Resume and recovery

1. Take the lock, and nothing else. The lock alone gives the directory, it is held until step 3 finishes, and nothing else about the session is read here: an index that is missing and a log that is corrupt are both failures a resume reports, and reporting either one before step 2 would leave the command the killed process started running beside the next session. A resume by explicit id therefore reaches step 2 without having read a byte, and a missing `meta.json` no longer has a fallback to reading the log because that read is what step 3 is for.
2. Reconcile `run/`: a command the previous process started may still be running, because a `kill -9` skips the group kill that every other exit path does on the way out. Each record names a process group; if the group still has a live member and the member leading it is still the one the record wrote, it is stopped, and `Stopped` is reported only once the group's membership is confirmed empty. It is stopped before anything else happens, because the turn is over and the commands this run is about to issue would otherwise race it ([ADR-0008](adr/0008-reconcile-an-orphaned-command.md)). A group with live members but no recorded leader, a group whose leader's start time does not match the record, a group whose signal cannot be delivered, and a process table `ps` cannot read within its second are each reported `Unverified` and left running rather than claimed stopped, so a record that can never be signalled expires and is dropped like any other one with no verdict. A record that cannot be settled is kept for a later attempt, until it is a day old, at which point it is dropped and reported `Unverified` with a reason saying it was discarded unverified, rather than warned about on every resume; and a record written by a different executor — a resume under another `sandbox.mode` — is discarded unread. The record is deleted by the call that wrote it, so an empty `run/` is the normal state. Reconciliation runs as soon as the session is locked, before the index or the log is read, before the config is loaded, before the task is read, before the system prompt is stored, and before provider credentials are checked, because every one of those can fail and a run that dies there must not leave the previous command running unattended. The task comes after this pass rather than before it because a `-` task waits for stdin to reach its end, which takes as long as whatever is writing to it, and because a task that is empty or cannot be read ends the run: read early, it would hold the previous command's settling for the whole wait and then return without settling it at all. It needs nothing the config supplies: the records are under the session's own directory, and the shell it settles them with is built from the stored session alone, so a config that does not load cannot come first. That shell is the local executor because this build has no other, and a record is settled only by the executor that wrote it, so the executor a second one needs has to be chosen from the record rather than from the config. Those waits block, so a caller driving sessions rather than waiting on one runs the pass on the blocking pool: held in place it would stall every other session a current-thread runtime is driving, and the watcher that turns Ctrl-C into a cancel would never get a turn. A record the executor could not read or parse is one warning line, not a silent skip: a command that may still be running is the thing the person can act on, and the record is kept rather than deleted because an unreadable record still names it. `Shell::reconcile_with` hands each verdict to its caller as the executor reaches it and returns both the verdicts it reached and the records it could not settle (`reconcile` is the same pass with a sink that drops them), and the pass returns each record it could not settle rather than printing it: the frontend that asked owns the screen, so `servo run` prints one `warning: <record>: <error>` line per record, and a surface puts it wherever a line of that kind belongs without wrecking its layout. A record left unsettled, and equally a `reaped` file this run could not read, is a command that may still be running and cannot be attributed to a turn, so step 5 says the outcome is unknown rather than claiming the stopped verdict another record produced. The warning names the file to inspect; a record that does not parse is one of them, because nothing in it names a group the executor is responsible for, so it is dropped and said once rather than reported as a group that ended. The verdicts themselves, each with the file name of the record that settled it, are written to `reaped` in the session directory (temp file plus rename, `0600`) as each one is reached, before the next record is touched, for the same reason `dropped` exists: the executor deletes the record it settled, so a run that dies before step 7 commits them would otherwise lose them for good, and a pass cut short keeps everything already settled. A verdict that cannot be written stops the pass where it is rather than letting it settle records into nothing: the records not yet reached are left on disk for a later resume, the frontend is handed one message saying so, and step 5 then reports the outcome as unknown. One window remains: a run that dies between the executor's deletion of a record and the write of its verdict loses that one verdict, which only storage inside the executor could close. The next resume reads that file and applies what it holds together with what its own reconciliation found: a verdict is kept against the file name of the record that settled it, so a later run settles that same record rather than forming a second opinion about it, and a fresh verdict for that record replaces the pending one whatever process it names, while a verdict whose record is unnamed falls back to the process number. The file is removed only after the interrupted results and the `command.reaped` records are appended. A `reaped` file that exists but cannot be read or parsed is one warning line handed to the frontend with the others — the pass itself prints nothing — and is left exactly as it is — it may hold the only account of a group that is still running — so nothing is written over it and it is not removed; a missing file is simply no outcomes.
3. Read `meta.json`, and scan `events.jsonl`. The index is read here and not before, because step 2 does not need it; a directory whose index is missing or names another session is rebuilt from the log, and one whose log holds no `session.created` is not a session at all, so the resume fails here with nothing left to reconcile. An incomplete final record (no trailing newline) is torn: truncate the file to the last good offset and record the dropped byte count. A complete record that fails to parse is corruption, not a torn tail: the open fails and the log is left untouched rather than truncated. The truncation offset, the length of the torn tail, and the new running total are written to `dropped` in the session directory (temp file plus rename) before the `set_len`, not after it, because the truncation destroys the only evidence of how long the tail was: a crash between the two would otherwise leave a log that lost bytes and a sidecar that never said how many. The recorded offset and length are what make a retried scan idempotent — a record naming the tail this scan found has already counted it, so it is not counted again, and a record holding a single bare number predates the offset and counts for no tail. Once the truncation succeeds the offset and length are cleared and only the total is kept, because the bytes they named are gone: the identity is written for the truncation it describes, never left behind as a claim about a tail a later scan might find. The sidecar survives so the loss outlives this process: an open that truncates nothing still reports what the sidecar holds, and the sidecar is removed only after the `session.resumed` record that carries the count is appended and synced. Because this runs after step 2, a log this process cannot read costs the resume its history, not the command the killed process left running.
4. Fold the events.
5. If the last turn has no `turn.finished`:
   - append `tool.finished{interrupted}` for each started-but-unfinished call
   - append synthetic results for each unexecuted tool call
   - append `turn.finished{reason:"interrupted"}`

   Step 2 answers the one question this repair cannot: what became of the command. When it stopped a group, left one alone, or found one already gone, the result of the call the log says was running — the last `tool.started` with no `tool.finished` after it, and the first unanswered occurrence of that id when a reply announced it more than once — says so in its `output_inline` instead of claiming nothing happened. When no verdict is available at all, the same result says its outcome is unknown and that the command should be checked rather than run again, because the record is deleted as the last thing a finished call does and a `kill -9` before that deletion leaves a started call nobody can settle. A verdict always wins over that note. A call that never started keeps an empty result, and the note survives the renderer: an interrupted result keeps whatever output it had, so `interrupted by user` no longer drops the sentence explaining it. When more than one record survives, the records cannot be told apart by turn, so the weakest verdict is used and a stopped group is never claimed beside an unverified one ([ADR-0009](adr/0009-record-a-reaped-command-in-the-log.md)). A record step 2 could not settle produces no verdict at all and is likewise unattributable, so it is ranked before every verdict: it leaves the outcome unknown while it might still be running.
6. Rebuild the system prompt (A5), write it as a blob, and append `session.resumed{recovered_events, dropped_bytes, system_prompt_sha256, system_prompt_blob}`, plus `model` and `provider` when this run serves the session with a different model than the log recorded (`run --resume -m …`). Without the flags, a resume keeps the model the last run used.
7. Append `command.reaped{pid, outcome, reason?}` for each group step 2 stopped or could not confirm stopped. Nothing is appended for a group that had already ended, and nothing is appended when there was no record. The frontend renders the line the person sees from these events, so the log and stderr cannot disagree.
8. Rebuild `bin/` and the socket.

The prompt blob goes out before the first request of the run, so the hash the log points at always resolves. A prompt that cannot be stored fails the run before the first event is committed: a record must never reference a blob that was not written. Prompt and model are the session that was stored, not the configuration: only an explicit `-m` moves them. The model that decides the endpoint is taken from the index after step 3 has rebuilt it from the log, so an index write that was dropped cannot point a resume at an endpoint the log says the session has left; a fresh session has no log to rebuild it from, so there the configured model decides.

Tool-call/result pairing invariant: after step 5, every assistant `tool_call` id has exactly one tool result. Providers reject requests otherwise. Results are matched by id and occurrence, in order, because a provider may reuse an id inside one turn. A property test enforces this invariant.

### Configuration

Config is JSON, loaded in layers. Each layer overrides the ones before it:

| Order | Source | Notes |
|---|---|---|
| 1 (lowest) | User config: `~/.servo/config.json` | `SERVO_CONFIG` replaces this path; `SERVO_HOME` replaces `~/.servo` |
| 2 | Project config: every `.servo.json` from the git repository root down to the cwd | Nearer files override farther ones. Outside a git repository, only the cwd is checked. A resumed session layers from the session's own `cwd`, not from wherever the resume was typed, so a resume runs with the configuration the workspace had. The surface a resume starts is chosen from those same layers, so they are read from the session's workspace before the surface is built: resuming project A from project B starts A's frontend, not B's. |
| 3 | Environment: `SERVO_MODEL`, `SERVO_BASE_URL`, `SERVO_API_KEY_ENV` | See environment overrides below |
| 4 (highest) | CLI flags: `-m/--model` | Same syntax as `model` |

```json
{
  "model": "openai/gpt-5",
  "providers": {
    "openai": {
      "api": "chat-completions",
      "base_url": "https://api.openai.com/v1",
      "api_key_env": "OPENAI_API_KEY",
      "extra_body": {},
      "headers": {},
      "pricing": { "input_per_mtok": 0.0, "output_per_mtok": 0.0 }
    },
    "github": {
      "base_url": "https://models.github.ai/inference",
      "api_key_env": "GITHUB_TOKEN"
    }
  },
  "sandbox": { "mode": "none" },
  "prompt": { "soft_budget_tokens": 2000 },
  "bash": {
    "default_timeout_s": 120,
    "max_timeout_s": 3600,
    "inline_output_bytes": 16384,
    "inline_output_lines": 400,
    "env_strip": []
  },
  "telemetry": { "otlp": { "endpoint": "http://localhost:4317", "include_content": false } },
  "plugin": {
    "jobs": { "max_log_bytes": 52428800 },
    "tui": { "disabled": true }
  }
}
```

- **Providers are named endpoints.** `providers.<name>` holds:
  - `base_url` and `api_key_env`: where requests go and which environment variable holds the key.
  - `api`: the `Provider` implementation that encodes for that endpoint. It defaults to `chat-completions`, the only one in core, which is the OpenAI-compatible Chat Completions wire format.
  - `extra_body`: merged into every request body (for example, reasoning params).
  - `headers`: extra request headers, sent on every request to that endpoint. For gateways that route or cache on one, such as OpenCode's `x-opencode-session`, or for a client-specific `user-agent`. Header names are case-insensitive and stored lowercased. The encoder's own headers (`authorization`, `content-type`, `accept`), and the framing headers it must control (`host`, `content-length`, `connection`, `transfer-encoding`), cannot be replaced: setting one is an error at load rather than a duplicate on the wire.
  - `pricing`: feeds cost display and evals.

  Two names can share an `api`. For example, `openai` and `github` both speak `chat-completions`. servo ships no built-in provider definitions; plugins may contribute them later. Until then, every provider is defined in config or environment.
- **Model resolution.** `model` is `<provider>/<model-id>` or a bare `<model-id>`:
  - With a prefix, the text before the first `/` must name a defined provider. Everything after it is the model id sent on the wire, so `openrouter/meta-llama/llama-4` sends `meta-llama/llama-4` to `openrouter`. An unknown prefix is an error listing the defined provider names.
  - A bare id is matched against a family table in core: `gpt-*`, `o<digit>*`, `codex-*` → `openai`; `claude-*`, `sonnet-*`, `opus-*`, `haiku-*` → `anthropic`; `gemini-*` → `google`. The inferred name must be a defined provider. No match, or no such provider, is an error whose hint suggests the `<provider>/<model-id>` form.
  - The resolved provider name and model id are recorded in `meta.json` and in each `model.request` event.
- **Environment overrides.**
  - `SERVO_MODEL` overrides `model`.
  - `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` override the resolved provider's `base_url` and `api_key_env`.
  - If the resolved provider is not defined in any file, these variables define it. Setting `SERVO_MODEL`, `SERVO_BASE_URL`, and `SERVO_API_KEY_ENV` is therefore enough to run with no config file.
- **Merge:** objects merge key by key; scalars and arrays replace.
- `sandbox.mode` defaults to `none`. An absent `telemetry.otlp` disables telemetry.
- **Required, no defaults:** `model`, plus the resolved provider's `base_url` and `api_key_env`. The variable that `api_key_env` names must be set and non-empty. Every check runs at startup, so a missing key never fails on the first request.
- **User-only keys:** a project `.servo.json` may not set:
  - `providers.*.base_url`, `providers.*.api_key_env`, `providers.*.api`, or `providers.*.headers`
  - anything under `sandbox`
  - `plugin.*.disabled`
  - `bash.env_strip`
  - anything under `telemetry`

  A cloned repository could otherwise send the API key or transcripts elsewhere, or weaken sandboxing. Setting one is an error naming the file and key, and these keys come only from user config, environment, or flags. A project may set `model`, including a provider prefix, because it can only choose among endpoints the user defined.
- Unknown keys are errors. Inside `plugin.<id>`, core reserves `disabled` and `hook_timeout_s` and the plugin validates the rest. A `plugin.<id>` for a plugin that isn't compiled in is an error, so a typo can't silently leave a plugin enabled. Until the milestone that reads a key lands, setting it is also an error, and the hint says so: `pricing` and `telemetry` are valid config but not yet read, so they are rejected rather than silently ignored.
- **Errors are actionable:** each names the source (file path, environment variable, or flag), the key path, and the fix, in the standard shape:

```text
error: /repo/.servo.json sets providers.openai.base_url, which only user config may set
  hint: move it to ~/.servo/config.json or set SERVO_BASE_URL
```

## Interfaces

### CLI surface (M0)

| Command | Behavior |
|---|---|
| `servo` | Start a new interactive session in the TUI |
| `servo run [--events jsonl] [--no-stream] [-q\|--quiet] [-m\|--model M] [--resume[=ID]] <task\|->` | Headless run (see Frontends) |
| `servo session [ls] [--all] [--json]` | List sessions for the current directory (or all of them), newest first; `ls` is the default sub-command |
| `servo session resume [id]` | Resume the given session, or the latest one in the current directory, in the frontend |
| `servo session inspect --system-prompt [--json]` | Render the system prompt, tool schema, and per-contribution sizes for the current config |
| `servo session inspect request <session> <seq>` | Re-materialize a request body and verify its hash |
| `servo plugin [ls] [--json]` | List the plugins this build links, in load order, with whether the settings left each on and the commands, hook points, and prompt blocks it contributes; `ls` is the default sub-command |
| `servo run --cmd <name> [args…]` | Run one installed command as the model would, with no model in the loop (debugging); needs no endpoint configured, and a name nothing hosts exits 127 |
| `servo run --resume[=ID] <task\|->` | Continue a stored session headlessly, with `--resume` alone meaning the latest one in this directory |

Commands group by subject rather than by kind: everything about stored sessions is under
`session`, and a debugging run of one command is a mode of `run`, not a sibling of it. A
sub-command is only ever named in its parent's page, so the index stays three lines long.

Resuming splits by surface, so a frontend and a script never contend for one command:
`session resume` opens the transcript in the frontend, and `run --resume` continues it without
one. The id rides on the flag (`--resume=01ABC`) rather than the next word, because the next
word is the task; a bare `--resume` takes the latest session in the current directory.

Arguments are parsed with `lexopt`, a single-dependency iterator with no derive macro; the
help text and the error messages are written out here rather than generated, because both are
product surface: every line is reviewed, and the two-line shape stays. `--json` output is stable
from M0. All errors go to stderr as `error: <what>\n  hint: <fix>` and exit 2.

A model failure is the one error that is not a usage error: it exits 1, and the `error:` line is the `model.error` message. When the failure points at a key the person can change, one `hint:` line follows it naming that key — the auth variable for a 401 or 403, `base_url` for a 404 or 405 and for a connect failure, the model for a rejected body. A failure that says nothing about the configuration gets no hint rather than a wrong one. `--events jsonl` still writes the log to stdout, and the `error:` and `hint:` lines still go to stderr.

Help discloses progressively, because it is context a model reads and pays for. `servo --help`
(and `servo help`, and `-h`) is the index only: a usage line, the command list, and the pointer to
each command's own page. A command's arguments, options, and what it prints appear only for that
command — `servo run --help`, `servo session inspect request --help` — and `servo help <command>`
names the same page, following sub-commands: `servo help session inspect request`. An unknown
option's hint points at both: the index, then the command's page.

The rendered prompt does not depend on which model serves it, so
`servo session inspect --system-prompt` renders with no model set: on a machine that has not
been pointed at an endpoint yet it still validates the rest of the configuration and
answers. `servo run` and every command that makes a session still require a model.

A command whose surface is not in the build yet — `session resume` and `session inspect request`,
the terminal for a bare `servo` — parses and then exits 2 with a hint naming what does work
today. A missing feature and a typo must not look alike.

### Internal protocols

The specs live in [tech/protocols.md](tech/protocols.md):
- **Dispatcher protocol:** JSON-RPC 2.0 over NDJSON on the Unix socket. Methods are `command.invoke` with streamed `command.output` notifications.
- **Event schema** in the log and on the broadcast channel.
- **Serve protocol** (M2): `servo serve --stdio`.
- **External plugin protocol** (M1): JSON-RPC over the plugin subprocess's stdio.

M0 has no out-of-process transport for sessions, but every `SessionHandle` call and event has a `servo-protocol` type. A loopback test serializes and deserializes all of them through an in-process JSON-RPC transport, so the M2 `serve` boundary exists from day one.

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

Measured on macOS against a release build with `python3 scripts/tui-bench.py --runs 10` in a
120x40 pty: cold start to first frame 14ms median and 14ms worst, keypress to render 0.2ms, idle
resident set 7MB. Both are read from a frame's own `at_unix_us` stamp — cold start against the
harness's spawn time and a keystroke against the harness's write — so the wait between the write and
the loop reading the key is in the keystroke, and nothing the harness did after the frame landed is
in either. The trace holds only lines written under the `servo_tui` target, so another crate logging
at debug is not a frame. Delta arrival to render is instrumented but needs a provider stream, so the
harness does not cover it.

The model-facing budgets (base prompt ≤400 tokens, soft total 2000) are checked through `servo session inspect --system-prompt --json`, wired into `task verify`.

## Failure Modes

| Failure | Detection | Behavior | Recovery |
|---|---|---|---|
| Model endpoint errors/rate limits | HTTP status, connect error | Retry with backoff (Providers). The UI shows the attempt and delay. | After 6 attempts: `model.error`, turn ends with an error, input preserved |
| Mid-stream disconnect | Stream error | The text that arrived is committed as `model.response`, then the turn ends with an error | Rerun the task |
| Malformed tool call | JSON parse or schema failure | Tool result `invalid arguments: …` | The model retries itself |
| Command hangs | `timeout` | SIGINT, 2s, SIGKILL on the process group | Persistent shell reset and the model told (A3) |
| Backgrounded child holds pipes | The bash process exited but pipes are still open | Drain for 100ms, then return | The child keeps running. The model is advised to use `job`. |
| Huge or binary output | Size or byte classification | Truncate or replace, save the full output | Model reads the file if needed |
| Process crash / `kill -9` | Next open: partial line, unfinished turn | Take the lock alone and reconcile `run/` first, then persist the truncation offset, tail length and running total, truncate, synthesize interrupted results, and warn about the dropped bytes | `servo run --resume`, or `servo session resume` in the frontend |
| Corrupt log on resume | A complete record that does not parse | `run/` is reconciled before the log is read, so the command a killed process left running is stopped even though the resume then fails and reports the corruption | Repair or move the session directory |
| A verdict that cannot be stored | `reaped` cannot be written | The pass stops where it is, the records not yet reached are left on disk, one warning says so, and the interrupted outcome is reported as unknown | Free space and resume again |
| Concurrent open of a session | `flock` fails | `SessionLocked{pid}` error, exit 2 | User closes the other process or resumes another session |
| Disk full on append | `ENOSPC` | Session stops before the next model request. The failure is reported on stderr, not in a log that cannot be written. | User frees space and retries the turn |
| Plugin hook error/panic/timeout | Result, `catch_unwind`, timer | That plugin's hooks are disabled for the session, with one `plugin.error` | Fix the plugin. Other plugins are unaffected. |
| Plugin startup failure | `register` returns Err | servo refuses to start and names the plugin | Disable it in config |
| Duplicate command name | Registry insert | Startup error naming both plugins | Disable or rename one |
| Command named `servo` | Registry validation | Startup error naming the plugin, because the shim would shadow the harness | Rename the command |
| Prompt over soft budget | Estimate > budget | Warning listing top contributors. Session proceeds. | Trim plugins or raise the budget |
| Socket token misuse | Token mismatch | Request rejected, warning logged | — |
| OTLP endpoint down | Exporter error | One warning per process. Spans dropped. | — |
| Runaway model loop (M0) | — | None automatic in M0 | Ctrl-C. M1 caps plugin. |

## Security

- **Execution:** M0 executes model-chosen commands with the user's permissions. This is a stated, accepted risk, recorded here and in the README rather than shown as a dismissable notice. M1's seatbelt executor becomes the default on macOS once shipped.
- **Prompt injection:** repository content can steer the model. In M0 the mitigation is human oversight, not containment. M1 adds containment (sandbox, network off) and escalation prompts.
- **Secrets:**
  - Provider keys come from env (M0) or the OS keychain (M1).
  - Keys are stripped from the bash env. The request log stores bodies only, never headers.
  - Config files must not contain keys. Config loading rejects an `api_key` field with a hint to use `api_key_env`.
  - Project `.servo.json` files cannot set user-only keys (see Configuration), so a cloned repository cannot redirect the API key or telemetry, weaken the sandbox, or disable plugins.
- **Dispatcher socket:**
  - The socket directory is 0700 and the socket is 0600. The 256-bit token is per session, compared in constant time, and lives only in the session's process env.
  - The directory has to be owned by the user and closed to group and other, which matters under the `/tmp` fallback: a directory anyone else can write to could have the socket swapped out from under a shim. A directory that fails the check refuses the start instead of using it.
  - The socket does not outlive the attempt that bound it: a start that fails while installing shims unlinks it, so the next start does not find a socket nobody serves.
  - A failed `accept` is retried, not fatal. One descriptor shortage must not leave every shim in the session connecting to a socket with no reader.
  - Any process the session spawns can call hosted commands. That is the design.
- **Telemetry:** off by default. Message content is excluded unless `include_content = true`. Nothing leaves the machine unless an endpoint is configured.
- **Plugins:**
  - Compiled-in plugins are trusted code.
  - M1 external plugins are trusted by being listed in global config.
  - Project-level config cannot define provider endpoints or change the sandbox (user-only keys). Letting it register commands or external plugins (M1) requires trusting the directory once.

## Decisions

| Decision | Chosen | Rejected | ADR |
|---|---|---|---|
| Model-facing tool surface | One bash tool + command index with `--help` disclosure | Many native tools; tool search; MCP-native tool lists | [0001](adr/0001-single-bash-tool-progressive-disclosure.md) |
| Plugin mechanism | Compile-time Rust crates now, JSON-RPC subprocess plugins in M1 | dylib/`abi_stable`; WASM components now | [0002](adr/0002-compile-time-plugins-then-jsonrpc.md) |
| Loop extensibility | Fixed loop + hooks + drivable `SessionHandle` | Swappable loop trait; hooks-only | [0003](adr/0003-fixed-loop-drivable-sessions.md) |
| Provider in core | OpenAI-compatible Chat Completions only | Multi-provider core; Responses API core | [0004](adr/0004-chat-completions-only-core.md) |
| Process model | One process per session | Always-on daemon | [0005](adr/0005-process-per-session.md) |
| License | FSL-1.1-MIT core, MIT SDK/protocol | PolyForm NC; BSL; AGPL+CLA; private | [0006](adr/0006-licensing.md) |
| Sandboxing | Pluggable executor; OS-native default (M1); Docker optional (M3) | Docker-first; no sandbox | [0007](adr/0007-sandbox-as-pluggable-executor.md) |
| Event log format | JSONL + content-addressed blobs | SQLite | Not an ADR (cheap to reverse; A8) |
| Jobs as a command | `job` command plugin | `background` tool field | Not an ADR (A1) |

## Testing Strategy

- **Unit:** the fold, the truncation, sentinel parsing, retry policy, prompt builder sizes, config validation, and the registry conflict rules.
- **Property tests (proptest):**
  - Any event sequence cut at any byte and then recovered yields a valid snapshot where every tool call has exactly one result.
  - `encode` is deterministic.
- **Integration, in-process against `servo-testkit`:**
  - The scripted provider and fake executor drive real sessions with real bash in a temp workspace.
  - Coverage: every non-human F1–F7 acceptance criterion whose behavior is not process-level.
- **End-to-end, against the `servo-e2e` mock server:**
  - Only where process behavior is the thing under test: signals and interrupt, kill and resume, sandboxing, the dispatcher socket and shims (including the `hello` extensibility test), a plugin command starting a child session and reading its answer, HTTP retry (scripted 429/500/disconnect), and a surface's rendering.
  - The mock server replays **scenario files** (YAML): ordered steps that assert on the incoming request (message count, last tool result regex, tool schema, and a regex over the whole body, so the wire's `stream` field and similar are pinned) and reply with scripted deltas, tool calls, or HTTP errors, as whole messages or as SSE events (`--no-stream` pins the first kind).
  - A scenario that sends a signal says what its countdown starts from. Interrupts start counting at the first request rather than at spawn, because a signal delivered before the frontend installs its handler kills the process with the default disposition, which would make the test a race instead of a proof.
  - Tests run the real `servo` binary with real bash.
- **Kill-and-resume test:** a scenario issues `sleep 30`. The test `kill -9`s the process mid-call, then runs `servo run --resume <follow-up>` headless and asserts the history and pairing. The same kill is used to check that the leftover command is stopped before anything that can fail: with the config broken, with the task empty, and with the log corrupted so the resume fails outright, the command is stopped first and the scenario watches a file the command writes to prove nothing is still writing after every servo process has exited.
- **Protocol loopback:** every `servo-protocol` type round-trips through JSON. The in-process JSON-RPC transport drives a full scenario.
- **TUI:** ratatui `TestBackend` snapshot tests (`insta`) for the key screens, plus unit tests for the state machine's rules and for what the surface routes: the `/name args` split, the alias a name resolves through, `/help` never drifting from the registered list, and a picker answer counted from one. Interrupt is tested through the handle.
- **TUI under a pty:** the surface is the one thing that only works under a real terminal, so `testing/e2e/tests/tui.rs` runs the real binary behind a pty and asserts on what a person would read. Terminal output carries frame *differences*, not screens, so `common/screen.rs` replays the cursor moves and erases onto a grid and the assertions are made against that grid. Covered there: a typed line reaching the model and the reply rendering, ctrl-c stopping a turn within two seconds, ctrl-c at an idle prompt leaving, a `/<name>` line running the command a plugin registered without the model hearing about it, and `/help` listing what the build has.
- **Benches:** the Performance Targets above, run with `task bench`. A change that regresses a target by more than 20% is reverted or justified in the commit message.
- **Evals (manual, not CI):**
  - `evals/benchmark` is a Harbor installed-agent adapter modeled on FreeHand's. It copies the Linux musl `servo` binary into the task container and runs `servo run --no-stream --events jsonl -`. It parses `usage` from events and prices tokens from a fixed table in the adapter config.
  - Results go to JSON per run: pass/fail/errored per task, tokens, cost, and wall time.
  - The task subset is 10 Terminal-Bench 2.0 tasks, sampled once with a fixed seed and stratified by difficulty. It is committed to `evals/benchmark/tasks.txt` before the first baseline and never changed after that. A new subset means a new file and a new baseline.
- **Verification gate:** the gate is `task verify`: `fmt:check`, `clippy -D warnings`, `nextest` plus doctests (the doctest step searches for a fenced block in a doc comment first and only builds the rustdoc harnesses when one exists), `cargo deny`, and `task deps:rule`. It runs in CI (`.github/workflows/ci.yml`) on every PR as parallel jobs on Ubuntu — formatting and the non-compiling audits, clippy, unit tests with doctests, and the end-to-end suite — and the `Verification gate` job requires all five, so it is green only when every gate ran and passed. Every job that runs as a PR check has a 10 minute hard cap (`timeout-minutes`) and an 8 minute soft cap, which the gate reports from the run's job durations; a job that crosses the soft cap is optimized, parallelized, or sharded rather than given a longer timeout. Locally the rule is the minimum the change needs: `task verify:changed` maps the diff to the crates it touches plus their dependents and runs formatting, clippy, and `nextest` for that set, adding the end-to-end suite when the binary or the suite changed. The full `task verify` is for build and gate inputs (any workspace manifest, `Cargo.lock`, `rust-toolchain.toml`, `Taskfile.yml`, `scripts/`, `.github/`) and for reproducing CI; `task build:musl` still runs before tagging.

## Rollout and Observability

- **Distribution:** `cargo install --git`, plus GitHub Release binaries for macOS (arm64, x86_64) and Linux musl (x86_64, aarch64) produced by `task build:musl` and attached to a tag manually.
- **Versioning:**
  - semver.
  - The event schema carries `schema_version` in `session.created`. Readers handle older versions, and only additive changes are allowed within a major version.
- **Tracing:**
  - Spans: `servo.session`, `servo.turn`, `gen_ai.chat`, `servo.tool.bash`, `servo.command`, and `servo.hook`. The `gen_ai.chat` span carries the GenAI semantic conventions: `gen_ai.system`, `gen_ai.request.model`, `gen_ai.usage.input_tokens`/`output_tokens`, and `gen_ai.response.finish_reasons`.
  - Exported over OTLP when configured (M1). Until then the surface's frame span is the only one wired: it writes to the file `SERVO_TUI_TRACE` names, and to nothing when the variable is unset.
- **Personal SLO:** none formal. The success metrics in the PRD are the health signals.

## Milestone Design Notes (M1–M3)

| Milestone | Item | Design |
|---|---|---|
| M1 | Seatbelt sandbox | Executor plugin (above). The profile is generated from policy config. Denials are detected from exit status plus the `Sandbox: … deny` pattern in output, triggering the escalation hook. |
| M1 | AGENTS.md | Prompt contribution: the root `AGENTS.md` verbatim, capped at 1500 tokens, plus one line noting that nested `AGENTS.md` files exist when found |
| M1 | Skills | `skill` command. Index lines are generated per skill (name + description from frontmatter). `skill show <name>` prints the body and lists bundled files. |
| M1 | MCP | `mcp` plugin. Each configured server becomes the command `mcp-<server>`. `--help` lists tools. `mcp-<server> <tool> --json '<args>'`, or flags generated from simple JSON Schemas. |
| M1 | External plugins | Subprocess speaking JSON-RPC over stdio ([protocols.md](tech/protocols.md#external-plugin-protocol-m1)). SDKs for Rust, then Python (`@tool` decorator), then TypeScript. |
| M1 | Context management | `context` command: `usage`, `drop <ids>`, `summarize <ids> --text`, `pin <ids>`. Edits are `context.edit` events applied by the default `ContextPolicy`. A meter hook appends `[context: used/limit]` to tool results. |
| M1 | Hooks for users | `hooks` plugin: `[[hooks]]` config entries run scripts with event JSON on stdin. A non-zero exit on `tool_before` denies the call. |
| M1 | Undo/checkpoints | `checkpoint` plugin: a shadow git repo under the session directory, snapshotted on `tool_after` when the workspace changed. `/undo` restores. |
| M1 | Providers | `anthropic` (Messages API) and `openai-responses` plugins |
| M1 | Subagents, `/btw`, caps, cost, keychain | As in the Session API table. Cost uses provider `pricing`. Keychain through the `keyring` crate. |
| M2 | Desktop | Tauri app. Per session it spawns `servo serve --stdio`. Sessions are shared with the CLI through the same store and locks. |
| M2 | Canvases/extensions | `CanvasSpec` registry contribution (id, title, web entry). The serve protocol exposes `canvas.*` methods. Interface details are designed in M2 (Open Questions). |
| M2 | Inspector | Desktop view over events and request recipes, using `inspect` methods in the serve protocol |
| M3 | Linux sandbox, Docker | Executor plugins. Docker keeps the loop on the host and runs `docker exec` with the socket bind-mounted. |
| M3 | ACP, web UI | Frontend plugins over `SessionManager` |

## Risks

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| Minimal prompt underperforms FreeHand on the subset | Medium | High: the premise | M0 eval baseline. Prompt is iterated with evals. Prompt contributions are inspectable. |
| Command index outgrows the budget as plugins accumulate | Medium | Medium | Soft budget warnings, per-server MCP commands, the 60-word summary cap |
| Persistent shell sentinel protocol breaks on odd output (sentinel in output) | Low | Medium | Per-call random nonce plus the `\x1e` prefix. Fuzz test. |
| Compile-time plugins make external plugin authorship slow until M1 | High | Low | Accepted. The owner is the only author in M0. |
| FSL deters contributors | Medium | Low | MIT for the SDK and protocol. Revisit trigger in ADR-0006. |
| Hook API churn breaks plugins in M1 | Medium | Medium | `servo-plugin-api` versioned. Changes are additive only after M0. |

## Open Questions

- **Published crate prefix:** deferred until the Rust plugin SDK is first published (M1). Decide on a crates.io prefix then, because `servo` is taken.
- **Canvas and extension interfaces:** deferred to M2 design. They depend on how M0/M1 plugin interfaces hold up (PRD Open Questions).
- **Linux sandbox backend** (Landlock + seccomp vs bubblewrap): deferred to M3. Decide based on kernel support on the owner's machines at that time.
- **WASM plugins:** deferred (PRD). Revisit only if subprocess plugins prove too slow or hard to distribute.
