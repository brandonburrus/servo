---
type: User Journeys
title: User journeys
description: The lifecycle of a session and the seven end-to-end journeys Servo must support, each named for its actor.
tags: [spec, product, journeys]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:26:31Z" }
---

# User journeys

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [PRD](../PRD.md) · **Delivery**: [Roadmap](../ROADMAP.md)

A journey is the unit of acceptance: it names who is doing the work, what they start with, and what they get. A feature that no journey reaches is not worth building.

## Lifecycle Journey

Servo is a personal tool, so awareness and consideration are replaced by building and first setup.

| Stage | Goal | Touchpoints | Emotional state | Friction / drop-off |
|---|---|---|---|---|
| Install and first setup | Get a working binary pointed at a model | `cargo install`, release binary, config file, API key environment variable | Eager, impatient | Unclear config errors; a missing key that fails only on the first request |
| First value (activation) | Finish one real repository change in the terminal UI without switching tools | Terminal UI, bash tool output, session log | Testing whether minimal really works | The model flails without a capability it needed; output floods the screen |
| Habitual use | Reach for Servo first for every coding task | Resume, command index, plugins | Confident or frustrated depending on feature gaps | A missing parity feature (sandbox, AGENTS.md, subagents) sends the owner back to Claude Code |
| Extension | Add a capability in an afternoon | Plugin interface, `servo session inspect --system-prompt`, tests | Ownership | The plugin interface lacks a needed extension point and forces a core change |
| Churn | Quietly stop using Servo | Returning to Claude Code / the Copilot app | Resigned | Parity gaps not closed fast enough; eval results falling below the recorded baseline |

- **Activation moment**: the first real repository change completed end to end inside Servo's terminal UI.
- **Highest-risk stages**: habitual use (closing the gaps that most often force switching) and extension (the zero-loop-change metric and extensibility acceptance tests).

## User Journeys

### Interactive coding session (daily driver)
- Trigger: the owner opens a terminal in a repository and has a coding task.
- Goal: "Get this change made while I watch and steer."
- Steps:
  1. Run `servo` in the repository; the terminal UI opens with the directory and branch on the title row, the model and the keys on the status row, and a rounded input box.
  2. Type the task; the model's reply streams in as formatted Markdown.
  3. Each bash command appears as a block — what it was for, the command, and the output as far as the configured level asks — closed by a mark, its duration, and a nonzero exit code where there is one.
  4. The owner types follow-ups while reviewing changes in their own editor.
  5. The owner presses Ctrl-C to stop a wrong direction; the model's turn and any running command stop and the owner redirects.
- Error states: the model endpoint is unreachable → the UI shows the error, retries automatically, and keeps the input so nothing is lost; a command runs past the timeout that the model set → it is killed and the model sees that it timed out; one runs past the default limit → it goes on as a background job, and the model is woken when it ends; output is huge → the model and the UI see a shortened version plus where the output was saved, up to the configured cap.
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
- Trigger: the terminal was closed, the machine slept, or Servo crashed.
- Goal: "Pick up exactly where I left off."
- Steps:
  1. Run `servo session resume` (the latest session a person started in this checkout) or `servo session resume <id>`; `servo session ls` lists recent sessions.
  2. The full conversation reappears; any turn interrupted by the crash is marked as interrupted.
  3. The owner continues typing.
- Error states: the session is open in another Servo process → the owner is told which process holds it and how to continue there, since only one process may write a session; a damaged final record → the damaged tail is dropped and the owner is told how many events were recovered.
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
- Error states: the name collides with another plugin's command → Servo refuses to start and names both plugins; the prompt exceeds `budgets.system_prompt_warn_limit` → a warning shows the size and the largest contributors.
- Completion signal: the model successfully uses the command in a session.
- Exit: the plugin stays enabled until disabled in configuration.

### Strip a built-in (daily driver)
- Trigger: the owner dislikes a built-in behavior.
- Goal: "Turn it off without forking."
- Steps: disable the plugin in configuration; restart; `servo plugin ls` shows it disabled and `servo session inspect --system-prompt` shows its commands gone.
- Error states: disabling something the session cannot run without (the only executor, the only model provider, or the only interface in interactive mode) → Servo names the missing capability and which plugins could provide it.
- Completion signal: the behavior is gone.
- Exit: none.

### See what the model sees (daily driver, evaluator)
- Trigger: the model behaved strangely or a change to a plugin needs checking.
- Goal: "Show me exactly what went to the model."
- Steps: `/inspect` in the terminal UI or `servo session inspect --system-prompt` shows the current system prompt and command index with sizes; inspect a recorded request as actually sent and view its full response; export traces when configured.
- Error states: tracing endpoint unreachable → the session continues and a single warning is shown.
- Completion signal: the owner finds the request that explains the behavior.
- Exit: none.

### Run the benchmark subset (evaluator)
- Trigger: a change to the loop, prompt, or a plugin that affects the model.
- Goal: "Did this make Servo better or worse, and at what cost?"
- Steps: run the benchmark runner with a model and the fixed 10-task subset; each task runs Servo headless in its own container; results report pass/fail, tokens, cost at a fixed price, and time per task, plus totals.
- Error states: a task's container fails to start → that task is marked errored, not failed, and excluded from the pass rate with a note.
- Completion signal: a results file with per-task and total figures.
- Exit: results are compared against the previous run.

<a id="features-m0"></a>
