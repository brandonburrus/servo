# Product Spec: servo

**Status**: Draft for review · **Owner**: @brandonburrus · **Last updated**: 2026-12-08

Milestones are named M0–M3. Feature priorities (P1/P2/P3) rank features *within* a milestone. The confirmed scope contract used P0–P3 for milestones; M0 = P0 (MVP), M1 = P1 (daily driver), M2 = P2 (desktop), M3 = P3 (expansion).

## Vision

servo is a personal AI coding agent harness that its owner controls end to end. The model gets almost nothing: a short descriptive prompt, a single bash tool, and an index of commands it can discover on demand. The human gets everything a mature harness offers: a polished terminal UI, sessions that survive crashes, full visibility into what the model sees, and later a desktop app with canvases and extensions. Every feature beyond the core loop is a plugin, including the built-in ones, so any of them can be removed and anything can be added without touching the core.

## Problem Statement

The owner daily-drives Claude Code and the GitHub Copilot app and values their extensibility and quality-of-life features: subagents, `/btw` side questions, voice, dynamic workflows, canvases (such as the browser canvas), extensions, and built-in PR merge workflows. Those harnesses also hard-code large prompts, dozens of tools, reminders, and automatic compaction, which the owner cannot strip out or reshape.

Microsoft's FreeHand shows the opposite approach wins with frontier models: one bash tool, a ~200-word prompt, and a model-managed context scored highest and cost least against first-party harnesses across five benchmarks. But FreeHand lacks the mature features above, is built in a language the owner does not want to own, and its agent loop is not designed to be reshaped by plugins.

Today the owner copes by switching between harnesses per task and living with behavior they cannot change. That fails because no single tool gives both a minimal, model-respecting core and the human-facing features, under the owner's full control.

## Target Users

| Persona | Role and context | Key characteristic |
|---|---|---|
| Daily driver (the owner) | Solo developer using an agent harness for most coding work in the terminal now, in a desktop app later | Uses frontier models only; wants to see and change everything the harness does |
| Plugin author (the owner) | Extends servo with new commands, providers, executors, and UI | Writes Rust first, Python second, TypeScript third |
| Evaluator (the owner) | Measures servo against FreeHand and first-party harnesses after changes | Needs repeatable, comparable runs with score, cost, and time |

Other people using servo is possible later (source-available license), but no v1 decision is made for them.

## Success Metrics

| Metric | Target | How measured |
|---|---|---|
| M0 dogfood | The owner completes at least one real multi-file change to the servo repository entirely inside servo's terminal UI | Session log for that change exists; the change is merged |
| Core stability under extension | After M0, zero features in M1–M3 require changes to the agent loop itself (additions to the plugin interface are allowed) | Review of each feature's change set |
| Model-facing surface | The base prompt the model sees, excluding the command index, stays at or under 400 tokens | `servo session inspect --system-prompt` output, measured per release |
| Crash safety | 100% of sessions killed mid-turn resume with full conversation history | Automated kill-and-resume test in the suite |
| Eval baseline (M0) | Score, total tokens, cost, and wall time are recorded for a fixed 10-task benchmark subset with one frontier model | Eval run output stored per run |
| Eval parity (M1) | On the same 10-task subset and model, servo's pass rate is at or above FreeHand's, at no more than 10% higher cost per task | Side-by-side eval runs |
| Habitual use (M1) | servo is used for at least 5 sessions per week for 4 consecutive weeks | Session store counts |

## Scope

### In scope (M0: MVP)

- Agent loop with a single bash tool: the model works only through bash, against any OpenAI-compatible Chat Completions endpoint
- Command plugins and progressive disclosure: plugins add commands the model sees as a short index and explores through `--help`
- Plugin system: every capability beyond the loop is a plugin that can be disabled in configuration
- Interactive terminal UI comparable to Claude Code's interactive mode, itself a removable plugin
- Headless mode: `servo run "<task>"` runs a task to completion and exits
- Sessions persist automatically and resume after closing or crashing
- Inspectability: the exact requests sent to the model are recorded; a prompt inspector shows what the model sees; optional tracing export
- Background jobs: the model can start long-running commands and check on them later
- Evaluation: an offline test suite against a scripted fake model, plus a benchmark runner for a fixed 10-task subset

### Later milestones (in scope, not M0)

- **M1 Daily driver**: OS-native sandbox on macOS (writes limited to the workspace, network off by default, escalation on denial) as a pluggable executor; AGENTS.md loading; skills; MCP servers and decorated functions reachable as commands; context meter and model-managed context; user-configurable hooks; undo and checkpoints; Anthropic and OpenAI Responses provider plugins; out-of-process plugins in any language (Rust, Python, TypeScript); subagents; `/btw` side questions; secrets in the OS keychain; cost tracking; default session caps ($5, 200 turns, a token cap)
- **M2 Desktop**: desktop app sharing sessions with the CLI; Copilot-app-style extensions and canvases, including a browser canvas; visual session and context inspector; optional automatic compaction (off by default)
- **M3 Expansion**: Linux sandbox; container executor (loop on the host, bash in a container); dynamic workflows; PR agent-merge workflow; voice input; editor integration over the Agent Client Protocol; browser UI; self-update; opt-in telemetry; native Windows

### Out of scope

- A swappable agent loop: the loop is fixed and small; plugins observe, modify, and drive it but never replace it. Reopen if two or more planned features cannot be built on the extension points.
- Tuning for weaker models: servo targets frontier models, matching FreeHand's finding that minimal harnesses underperform with weaker ones. Reopen if the owner needs a cheaper model as a daily driver.
- Interactive programs inside bash (editors, password prompts, pagers): commands run without a terminal attached. Reopen if a common workflow cannot avoid them.
- Always-on background service: each session runs in its own process. Reopen if the desktop app needs sessions that outlive every client.
- A sandbox in M0: commands run with the owner's permissions, as in FreeHand. Covered in M1.
- Homebrew distribution and a plugin marketplace: no audience yet. Reopen when other users appear.
- Providers other than OpenAI-compatible Chat Completions in the core: they are plugins.

## Lifecycle Journey

servo is a personal tool, so awareness and consideration are replaced by building and first setup.

| Stage | Goal | Touchpoints | Emotional state | Friction / drop-off |
|---|---|---|---|---|
| Install and first setup | Get a working binary pointed at a model | `cargo install`, release binary, config file, API key environment variable | Eager, impatient | Unclear config errors; a missing key that fails only on the first request |
| First value (activation) | Finish one real repository change in the terminal UI without switching tools | Terminal UI, bash tool output, session log | Testing whether minimal really works | The model flails without a capability it needed; output floods the screen |
| Habitual use | Reach for servo first for every coding task | Resume, command index, plugins | Confident or frustrated depending on feature gaps | A missing parity feature (sandbox, AGENTS.md, subagents) sends the owner back to Claude Code |
| Extension | Add a capability in an afternoon | Plugin interface, `servo session inspect --system-prompt`, tests | Ownership | The plugin interface lacks a needed extension point and forces a core change |
| Churn | Quietly stop using servo | Returning to Claude Code / the Copilot app | Resigned | Parity gaps not closed fast enough; eval results worse than FreeHand |

- **Activation moment**: the first real repository change completed end to end inside servo's terminal UI.
- **Highest-risk stages**: habitual use (addressed by the M1 ordering, which closes the gaps that most often force switching) and extension (addressed by the zero-loop-change metric and the extensibility acceptance tests in M0).

## User Journeys

### Interactive coding session (daily driver)
- Trigger: the owner opens a terminal in a repository and has a coding task.
- Goal: "Get this change made while I watch and steer."
- Steps:
  1. Run `servo` in the repository; the terminal UI opens with the model name, session id, and an input box.
  2. Type the task; the model's reply streams in as formatted Markdown.
  3. Each bash command appears as a collapsible block with the command, a short output preview, exit code, and duration.
  4. The owner types follow-ups while reviewing changes in their own editor.
  5. The owner presses Ctrl-C to stop a wrong direction; the model's turn and any running command stop and the owner redirects.
- Error states: the model endpoint is unreachable → the UI shows the error, retries automatically, and keeps the input so nothing is lost; a command runs past its timeout → it is killed and the model sees that it timed out; output is huge → the model and the UI see a shortened version plus where the full output was saved.
- Completion signal: the model summarizes what it changed; the owner verifies.
- Exit: `/quit`, or Ctrl-C at an idle prompt; the session is saved.

### Headless task (evaluator, scripts)
- Trigger: a benchmark runner or a script needs a task done without a human.
- Goal: "Run this task to completion and tell me the result."
- Steps:
  1. Run `servo run "<task>"`.
  2. Progress is written to standard error; machine-readable events are available on request.
  3. The final model message is written to standard output.
- Error states: missing configuration → exits immediately with a non-zero code and a message naming the missing setting; model failure after retries → non-zero exit, session saved.
- Completion signal: process exits 0 with the final message on standard output.
- Exit: the session is saved and can be resumed interactively.

### Resume after crash or close (daily driver)
- Trigger: the terminal was closed, the machine slept, or servo crashed.
- Goal: "Pick up exactly where I left off."
- Steps:
  1. Run `servo session resume` (latest session in this directory) or `servo session resume <id>`; `servo session ls` lists recent sessions.
  2. The full conversation reappears; any turn interrupted by the crash is marked as interrupted.
  3. The owner continues typing.
- Error states: the session is open in another servo process → the owner is told which process holds it and how to continue there, since only one process may write a session; a damaged final record → the damaged tail is dropped and the owner is told how many events were recovered.
- Completion signal: the conversation history is visible and the next message works.
- Exit: as in the interactive session.

### Add a command with a plugin (plugin author)
- Trigger: the owner wants the model to have a new capability.
- Goal: "Give the model a new command without touching the core."
- Steps:
  1. Write a plugin that declares a command with a name, a description saying when to use it, and help text.
  2. Enable it in the build and configuration.
  3. Run `servo session inspect --system-prompt` to see the command in the index and the prompt size.
  4. Start a session; the model runs `<command> --help`, then uses it.
- Error states: the name collides with another plugin's command → servo refuses to start and names both plugins; the prompt exceeds the soft budget → a warning shows the size and the largest contributors.
- Completion signal: the model successfully uses the command in a session.
- Exit: the plugin stays enabled until disabled in configuration.

### Strip a built-in (daily driver)
- Trigger: the owner dislikes a built-in behavior.
- Goal: "Turn it off without forking."
- Steps: disable the plugin in configuration; restart; `servo plugin ls` shows it disabled and `servo session inspect --system-prompt` shows its commands gone.
- Error states: disabling something the session cannot run without (the only executor, the only model provider, or the only interface in interactive mode) → servo names the missing capability and which plugins could provide it.
- Completion signal: the behavior is gone.
- Exit: none.

### See what the model sees (daily driver, evaluator)
- Trigger: the model behaved strangely or a change to a plugin needs checking.
- Goal: "Show me exactly what went to the model."
- Steps: `/system-prompt` in the terminal UI (F5) or `servo session inspect --system-prompt` shows the current system prompt and command index with sizes; the session log holds every request and response exactly as sent; traces can be exported to a tracing backend.
- Error states: tracing endpoint unreachable → the session continues and a single warning is shown.
- Completion signal: the owner finds the request that explains the behavior.
- Exit: none.

### Run the benchmark subset (evaluator)
- Trigger: a change to the loop, prompt, or a plugin that affects the model.
- Goal: "Did this make servo better or worse, and at what cost?"
- Steps: run the benchmark runner with a model and the fixed 10-task subset; each task runs servo headless in its own container; results report pass/fail, tokens, cost at a fixed price, and time per task, plus totals.
- Error states: a task's container fails to start → that task is marked errored, not failed, and excluded from the pass rate with a note.
- Completion signal: a results file with per-task and total figures.
- Exit: results are compared against the previous run.

## Features (M0)

### Build order

The features are numbered F1–F7 for reading, not for building. They ship in
dependency order: **F1 (built) → F4 (built) → F2 (built) → F3 → F6 → F5 → F7.** F4
came first because the store needed nothing from anything else. F2 came next: its
independent test was headless, and it shipped the registry, the command index,
hooks, and child sessions. F3 needs F2 for the registry and F4
(`/resume` and `session resume` open a stored session in the frontend, so the
store must exist); the frontend and slash-command contributions are F3's own, on
top of F2's registry, because nothing before it could exercise them. F5 needs F4
(request recipes are read from
the stored log). F6 is a command plugin, so it needs F2. F7 covers every other
feature's criteria, so it is written last. Hooks belong to F2, because the hook
chain is a registry contribution.

### F1. Agent loop with a single bash tool
- Serves: interactive session, headless task.
- Priority: P1. If only one feature ships, it is this one.
- Independent test: with nothing else built, `servo run "create notes.txt containing hello"` against a scripted fake model creates the file and prints the model's final message.
- Description: the model receives a short descriptive prompt and one tool, bash. It runs commands, sees their output, and continues until it replies without a command. Each command runs in a fresh process; the model may pass a directory to run it in. The model sets each command's timeout. A persistent shell that keeps its working directory and environment across commands is deferred to M1, so the tool has no parameter that names one until it ships.
- Acceptance criteria:
  - [ ] The model can only act through bash; no other tool is offered to it.
  - [ ] A directory change in one command does not affect the next; the model can name a directory to run a single command in.
  - [ ] A command exceeding its timeout is killed with its child processes, and the model is told it timed out.
  - [ ] Output larger than the inline limit is shortened for the model, with the full output saved and its location given.
  - [ ] Several commands requested in one model reply run in the order given.
  - [ ] A malformed command request from the model is returned to the model as an error; the session continues.
  - [ ] Works with any OpenAI-compatible Chat Completions endpoint configured by base URL, model name, and API key variable.
  - [ ] The reply streams as the endpoint sends it, and `--no-stream` asks for the whole body instead.
  - [ ] Transient endpoint failures (rate limits, server errors, network drops) are retried with increasing delay before failing.
  - [ ] The API key is not visible to commands the model runs.
- Inputs: task text, configuration (endpoint, model, key variable). Outputs: model messages, command results, file changes.
- Business rules: commands run with the owner's permissions in M0. There is no sandbox, and no notice says so: the risk is stated in the spec and in the README, and a notice on the first launch is a thing to dismiss rather than a thing that changes what runs.
- Edge cases: the model replies with text only → the turn ends; a command waits for input → it receives end-of-input immediately; a command prints binary data → shown as a short placeholder with the saved location.
- Dependencies: none.

### F2. Plugin system and command index
- Serves: add a command with a plugin, strip a built-in.
- Priority: P1.
- Independent test: build servo with `--features fixtures`, which installs the test-only `servo-fixture-plugin` and its `hello` and `delegate` commands; `servo session inspect --system-prompt` lists them; in a scripted session the model runs `hello --help` and then `hello world` and receives the plugin's output; and `delegate read the tests` starts a child session, whose turn the scripted endpoint answers, and the parent's command prints the child's answer and logs the child it spawned. No core changes are needed to add any of it.
- Description: plugins contribute commands the model can run from bash, reactions to session events (before and after model calls and commands, with the power to modify or block), user slash commands, model providers, command executors, and user interfaces. Plugins can also start and drive sessions of their own. Each command appears in the prompt as one index line (name and when to use it); details load only when the model runs its help.
- Acceptance criteria:
  - [x] A plugin adds a command without any change to the core.
  - [x] Any optional plugin can be disabled in configuration, and a disabled plugin contributes nothing. `core` and `headless` are fixed: they are what serves `bash` and runs the loop, so a session cannot exist without them, and configuring one off is an error. (The terminal UI plugin arrives in F3; its toggle is the same one.)
  - [x] Two plugins registering the same command name stop startup with an error naming both.
  - [x] Only each command's name and short description appear in the prompt; its help text does not.
  - [x] `servo session inspect --system-prompt` shows the full prompt, its estimated size, and each plugin's share.
  - [x] Exceeding the configurable soft prompt budget shows a warning but does not block the session.
  - [x] A plugin can block a command before it runs; the model receives the plugin's reason.
  - [x] A plugin can start a child session and read its result.
  - [x] A plugin listing shows each plugin, whether it is enabled, and what it contributes. A plugin the settings disabled is still listed, with nothing under it, because it is still in the build.
- Inputs: plugin build and configuration. Outputs: commands, behaviors, and UI available in sessions.
- Business rules: M0 plugins are compiled into the servo binary; any-language plugins arrive in M1.
- Edge cases: a plugin command shares a name with a program already installed → the plugin command wins inside sessions and a warning names the shadowed program; a plugin fails while starting → servo names the plugin and refuses to start.
- Dependencies: F1.

### F3. Interactive terminal UI
- Serves: interactive session.
- Priority: P1.
- Independent test: with F1, F2, and F4, launching `servo` opens the UI, a typed task completes against a scripted model with streamed text and command blocks visible, and Ctrl-C mid-command stops it.
- Description: a full-screen terminal interface modeled on Claude Code's interactive mode.
- Acceptance criteria:
  - [x] Multi-line input with history recall.
  - [x] Model replies stream as rendered Markdown, including code blocks.
  - [x] Each command shows as a block with the command, an output preview that grows while it runs, exit code, and duration; blocks expand to show the full captured output.
  - [x] A status line shows model, session id, and token usage from the last reply.
  - [x] `/model` switches the model for the next turn: the status line and every later reply name the new one, the session records the change, and a resume starts on the model the session ended on. A name that does not resolve leaves the session where it was. Asked mid-turn, it says the model changes between turns instead of holding the screen, because interrupt keys stay live.
  - [x] Enter sends a turn and Shift-Enter starts a new line; Up and Down walk the input history at its first and last line.
  - [x] Ctrl-C or Esc during a turn stops the foreground turn's model reply and any command it is running within 2 seconds; Ctrl-C while idle exits.
  - [x] Slash commands: `/help`, `/new`, `/resume`, `/model`, `/quit` (with `/exit` as an alias); plugins can add more.
  - [x] Disabling the UI plugin leaves `servo run` fully working.
- Inputs: keystrokes. Outputs: rendered conversation.
- Business rules: the UI shows only what the session reports; it holds no conversation state of its own.
- Edge cases: terminal resized mid-stream → layout reflows without losing content; very long output → preview stays bounded and scrolling stays responsive.
- Deferred, with what decides each: `/system-prompt` moves to F5, because it prints the prompt F5 is about; a job status line waits for F6, because there are no jobs to show; Ctrl-C reaching a nested turn waits for M1 agents: F2's `delegate` already starts a child whose turn outlives its parent's cancel, so the guarantee above holds for the foreground turn only; a session fork waits for M1's `/btw`; `serve` waits for M2.
- Not in this feature: mouse capture, tabs, `@`-mentions, tab completion, and paste markers (pasted text is inserted as it arrives); `/clear` and `/copy`; a read-only view of a locked session; the inline viewport; `plugin.tui.*` settings; and a one-time notice that there is no sandbox.
- Dependencies: F1, F2 (the registry it registers a frontend and its slash commands through), F4 (`/resume` and `session resume` read the store). The frontend and slash-command contributions it needs are F3's own, added on top of F2's registry.

### F4. Session persistence and resume
- Serves: resume after crash or close.
- Priority: P1.
- Independent test: start a headless task against a scripted model, kill the process during a command, then `servo run --resume` continues the stored session with every message before the kill plus an interrupted marker; `servo session resume` shows the same session in the frontend once F3 lands.
- Description: every session is saved continuously and can be listed and resumed from the terminal UI or headless mode.
- Acceptance criteria:
  - [x] Every message, command, and result is saved as it happens, not at exit.
  - [x] A killed session resumes with all completed messages; an in-flight command or model reply is marked interrupted.
  - [x] `servo session ls` lists sessions with their title and last activity, adds the directory under `--all`, and emits the whole record — start time included — under `--json`.
  - [x] `servo run --resume` with no id resumes the most recent session started in the current directory.
  - [x] A session open in one servo process cannot be written by another at the same time.
- Inputs: none beyond normal use. Outputs: stored sessions.
- Business rules: sessions are kept until the owner deletes them.
- Edge cases: the final saved record is partially written → dropped on load with a notice; disk full → the frontend shows an error and refuses to send until the session log can be appended to again.
- Dependencies: F1.

### F5. Inspectability
- Serves: see what the model sees.
- Priority: P2.
- Independent test: after a scripted session, the stored log reproduces each request exactly as sent, verifiable against a fingerprint recorded at send time; with tracing enabled, a local trace collector receives a trace with session, turn, model call, and command spans.
- Description: the exact model traffic is recorded; traces can be exported.
- Acceptance criteria:
  - [ ] Each request to the model can be reproduced byte-for-byte from the session log, and each full response is stored.
  - [ ] Credentials never appear in logs or traces.
  - [ ] Traces are off by default and turned on by setting an endpoint in configuration.
  - [ ] Message contents are excluded from traces unless explicitly enabled.
  - [ ] `/system-prompt` in the terminal UI and `servo session inspect --system-prompt` print the exact rendered prompt, with the command index and per-contribution sizes.
- Inputs: configuration. Outputs: session log, traces.
- Business rules: everything stays local unless the owner configures an export endpoint.
- Edge cases: trace endpoint down → session continues, one warning.
- Dependencies: F1, F3 (`/system-prompt` is a slash command it adds to the terminal UI), F4.

### F6. Background jobs
- Serves: interactive session, headless task.
- Priority: P2.
- Independent test: in a scripted session the model starts a background job that sleeps and prints, lists jobs, reads its output, and stops it.
- Description: the model can start a command in the background and later list jobs, read output, and stop them through a built-in command.
- Acceptance criteria:
  - [ ] Starting a background command returns immediately with a job id.
  - [ ] The model can list jobs with status, read output, and stop a job.
  - [ ] Jobs still running when the session ends are stopped.
- Inputs: commands. Outputs: job ids, job output.
- Business rules: implemented as a built-in plugin that can be disabled.
- Edge cases: a job produces unbounded output → stored output is capped and the cap is reported.
- Dependencies: F1, F2.

### F7. Evaluation and test harness
- Serves: run the benchmark subset; protects every other journey.
- Priority: P2.
- Independent test: the benchmark runner executes the 10-task subset with one frontier model and writes per-task and total score, tokens, cost, and time.
- Description: an offline suite drives servo against a scripted fake model; a benchmark runner runs servo headless inside standard benchmark task containers.
- Acceptance criteria:
  - [ ] The offline suite never calls a real model and runs on every change.
  - [ ] The offline suite covers each F1–F6 acceptance criterion that does not need a human.
  - [ ] The benchmark runner uses a fixed task list, fixed per-token prices, and non-streaming responses so runs are comparable.
  - [ ] Results include per-task pass/fail/errored, tokens, cost, and wall time.
- Inputs: model and credentials for benchmark runs. Outputs: results files.
- Business rules: benchmark runs use a key from the environment, never a stored login.
- Edge cases: task container failure → errored, excluded from the pass rate.
- Dependencies: F1–F6 (it covers their acceptance criteria).

## Open Questions

Only items the owner explicitly deferred or the interview left as assumptions to test.

- **Desktop app details** (canvas and extension interfaces): deferred to the M2 design, because they depend on how the M0–M1 plugin interface holds up.
- **WASM plugins**: deferred; reconsider only if out-of-process plugins prove too slow or too hard to distribute.
- **Assumption to test: frontier minimalism transfers to servo.** FreeHand's results may depend on details of its prompt and context handling. Cheapest test: the M0 eval baseline compared with FreeHand on the same 10 tasks and model.
- **Assumption to test: parity fits in plugins.** Subagents, `/btw`, canvases, and workflows are assumed buildable on the extension points. Cheapest test: write the subagent and `/btw` plugins first in M1 and count any loop changes they need.
- **Assumption to test: the owner will switch.** Cheapest test: the M1 habitual-use metric.
