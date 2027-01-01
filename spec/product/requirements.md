---
type: Feature Requirements
title: Feature requirements
description: "Acceptance-level requirements for each product area: the loop, plugins, the TUI, persistence, inspectability, jobs, checkpoints and undo, and evaluation."
tags: [spec, product, requirements]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# Feature requirements

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [PRD](../PRD.md) · **Delivery**: [Roadmap](../ROADMAP.md)

Each area states what must be true for the area to be considered done. Slices that deliver them are in the [roadmap](../ROADMAP.md).

These criteria describe intended behavior, not implementation status. Use the
[roadmap](../ROADMAP.md#deliverables) to see what is implemented, and
[acceptance tests](acceptance-tests.md) for the tests that prove each criterion.

## Agent loop with a single bash tool
- Serves: interactive session, headless task.
- Independent test: with nothing else built, `servo run "create notes.txt containing hello"` against a scripted fake model creates the file and prints the model's final message.
- Description: the model receives a short descriptive prompt and one tool, bash. It runs commands, sees their output, and continues until it replies without a command. Each command runs in a fresh process; the model may pass a directory to run it in. The model sets each command's timeout. A command that names a shell starts with the folder and exported variables that the last one in that shell left.
- Acceptance criteria:
  - The model can only act through bash; no other tool is offered to it.
  - A directory change in one fresh command does not affect the next; the model can name a directory to run a single command in.
  - A command exceeding its timeout is killed with its child processes, and the model is told it timed out. Without a timeout of its own, it goes on as a background job where the session has jobs.
  - Output larger than the inline limit is shortened for the model, with the output saved up to a configurable cap and its location given; output past the cap is counted but not saved.
  - Several commands requested in one model reply run in the order given.
  - A malformed command request from the model is returned to the model as an error; the session continues.
  - Works with any OpenAI-compatible Chat Completions endpoint, the Anthropic Messages API, the OpenAI Responses API, and Google's Interactions and Generate Content APIs, configured by base URL, model name, and API key variable.
  - The reply streams as the endpoint sends it — drawn as the text arrives, not held until the turn
    ends — and `--no-stream` asks for the whole body instead, which draws it once when the turn ends.
  - Transient endpoint failures (rate limits, server errors, network drops) are retried with increasing delay before failing.
  - The API key is not visible to commands the model runs.
- Inputs: task text, configuration (endpoint, model, key variable). Outputs: model messages, command results, file changes.
- Business rules: with the `none` executor, commands run with the owner's permissions. The unsandboxed Terminal MVP documents that risk in this spec and in the README rather than displaying a dismissible first-run notice.
- Edge cases: the model replies with text only → the turn ends; a command waits for input → it receives end-of-input immediately; a command prints binary data → shown as a short placeholder with the saved location.
- Dependencies: none.

## Plugin system and command index
- Serves: add a command with a plugin, strip a built-in.
- Independent test: build the unpublished `servo-agent-e2e` fixture binary `servo-fixture`, which composes `servo_agent::run` with the test-only `servo-agent-fixture-plugin` and its `hello` and `delegate` commands; `servo-fixture session inspect --system-prompt` lists them; in a scripted session the model runs `hello --help` and then `hello world` and receives the plugin's output; and `delegate read the tests` starts a child session, whose turn the scripted endpoint answers, and the parent's command prints the child's answer and logs the child it spawned. No core changes are needed to add any of it.
- Description: plugins contribute commands the model can run from bash, reactions to session events (before and after model calls and commands, with the power to modify or block), user slash commands, model providers, command executors, and user interfaces. Plugins can also start and drive sessions of their own. Each command appears in the prompt as one index line (name and when to use it); details load only when the model runs its help.
- Acceptance criteria:
  - A plugin adds a command without any change to the core.
  - Any optional plugin, including the TUI, can be disabled in configuration and then contributes nothing. Configuring the required `core` plugin off is an error.
  - Two plugins registering the same command name stop startup with an error naming both.
  - Only each command's name and short description appear in the prompt; its help text does not.
  - `servo session inspect --system-prompt` shows the full prompt, its estimated size, and each plugin's share.
  - Exceeding the configurable soft prompt budget shows a warning but does not block the session.
  - A plugin can block a command before it runs; the model receives the plugin's reason.
  - A plugin can start a child session and read its result.
  - A plugin listing shows each plugin, whether it is enabled, and what it contributes. A disabled plugin is still listed, with no contributions.
- Inputs: plugin build and configuration. Outputs: commands, behaviors, and UI available in sessions.
- Business rules: built-in plugins compile into the Servo binary; plugins from other people are packages of skills, MCP servers, hooks, agents, and commands, planned with `F183`.
- Edge cases: a plugin command shares a name with a program already installed → the plugin command wins inside sessions and a warning names the shadowed program; a plugin fails while starting → Servo names the plugin and refuses to start.
- Dependencies: the agent loop.

## Interactive terminal UI
- Serves: interactive session.
- Independent test: launching `servo` opens the UI, a typed task completes against a scripted model with streamed text and command blocks visible, and Ctrl-C mid-command stops it.
- Description: a full-screen terminal interface drawn in Servo's own visual system ([`spec/DESIGN.md`](../DESIGN.md)): a title row saying where the session runs, the transcript, a dock for turns waiting behind a running one, a rounded prompt field, and a status row naming the model and the keys.
- Acceptance criteria:
  - Multi-line input with history recall.
  - Model replies stream as rendered Markdown, including code blocks.
  - Each command shows as a block of description, command, and (at the `output` level) the output under it, closed by a mark and a summary carrying the duration and a nonzero exit code. A block that holds only a preview says how much is left out, and never names the file that the output was saved to. `tui.bash_verbosity` decides how much is drawn and `command` is the default; a failure shows its output whatever the level. Blocks expand to show the full captured output.
  - `tui.transcript_verbosity` is `full` or `condensed` (default). In condensed mode contiguous pure thoughts, working or succeeded commands, the background jobs those commands start, and the questions those commands ask fold into one Transcript Rollup naming only the Transcript Rollup components it contains: `Thought for <total>`, `ran <N> commands`, `read <N> web pages`, `started <N> background jobs`, `asked <N> questions`, `loaded <N> skills`, and `called <N> MCP tools`. A successful `job start` counts as a started background job instead of a command; failed or unclosed starts do not count. A successful MCP tool call counts as a called tool instead of a command; listing, searching, and reading the help of a server's tools are not calls. A web page that [`fetch`](../tech/web-pages.md) read counts as a page instead of a command. The current action stays visible until the next arrives; a settled trailing pure thought folds immediately into the Transcript Rollup, and a closed thought on prose answering a group folds into that group's Transcript Rollup without a duplicate row; prose, notes, failures, and user turns stay visible and split groups. A group opens with the [transcript cursor](../tech/surfaces.md#transcript-cursor) or a click, and so does each member; closed turns and idle groups fold whole.
  - The title line shows the folder, the branch, and how full the context is; the status line shows the model on the left and the keys on the right. Config rearranges both. The session ID is printed on exit.
  - `/model` switches the model for the next turn: the status row and every later reply name the new one, the session records the change, and a resume starts on the model the session ended on. A name that does not resolve leaves the session where it was. Asked mid-turn, it says the model changes between turns instead of holding the screen, because interrupt keys stay live.
  - Enter sends a turn, Shift-Enter starts a new line, and Ctrl-Enter (Alt-Enter on a terminal that cannot send it) is the alternate submit, which while a turn runs does the other of steering the line into that turn and queueing it that `tui.submit_while_running` does not choose for Enter, and the status row names it; Up and Down walk the input history at its first and last line.
  - Ctrl-C or Esc during a turn stops the foreground turn's model reply and any command it is running within 2 seconds, and with them a child turn that command is waiting on, at any depth, even when the command ignores SIGINT; Ctrl-C at an empty idle prompt exits.
  - Slash commands: `/help`, `/new` (with `/clear` as an alias, which keeps the session it leaves and names it), `/sessions` (with `/resume` as an alias), `/copy [n]` (the last reply, as Markdown, to the clipboard, without the characters a terminal or editor would act on), `/model`, `/quit` (with `/exit` as an alias); plugins can add more.
  - A paste is not typing: line breaks are normalised, a paste over 10 lines or 1,000 characters is held behind one `[Pasted N lines]` placeholder and sent whole, and pasted text is never a command, a shell line, a mention, a reference, or a reason to open the completion list.
  - One completion list names commands and skills after a leading `/`, only skills after a later `/` that begins a word, workspace files after a typed `@`, and the repository's issues and PRs after a typed `#` when the `github` plugin is active, and the other sessions after a typed `&`, says which on its top edge, and lets a directory be walked into. Completing a skill mid-prompt replaces only that word and keeps the words around it; submitting a prompt that names a skill after a later `/` loads the skill and sends the prompt as its arguments, with any mentions attached. The files honour `.gitignore`, and reading them never holds up typing.
  - A typed `@path` sends the file's text with the line when it is inside the workspace and outside the sandbox's protected paths, a text file, and within the size limits; a mention that cannot be read is sent as typed with a warning that says why, and the transcript shows the typed words with one row per file.
  - A typed `#<number>` naming an issue or PR of the workspace's GitHub repository sends its title and bounded body as a `<github-reference>` block through `gh`'s own login, in a trusted project with a known repository; typing `#` offers the repository's issues and PRs, open first, with cached reads; a reference that cannot be resolved is sent as typed with a warning that says why, and with the plugin off, the project untrusted, or no known repository it stays plain words.
  - A typed `!command` runs through the session's executor without a model request, shows its output as a command block, can be stopped with Ctrl-C, and is read by the model with its next turn; while a turn runs it waits in the field with a warning, and a command with a large paste in it is shown in full before it runs.
  - Ctrl-E, between turns, writes the line in `$VISUAL` or `$EDITOR` and takes the result back; a failing editor leaves the line as it was, and Ctrl-E no longer moves to the end of the line (End does).
  - Disabling the UI plugin leaves `servo run` fully working.
- Inputs: keystrokes. Outputs: rendered conversation.
- Business rules: the UI shows only what the session reports; it holds no conversation state of its own.
- Edge cases: terminal resized mid-stream → layout reflows without losing content; very long output → preview stays bounded and scrolling stays responsive.
- Deferred from the interactive baseline: the prompt and job views depend on inspectability and background jobs. The roadmap tracks `serve` separately; forking a session at a finished turn shipped later as `F7` (`/fork`).
- Not in this feature: tabs and the inline viewport (both evaluated and not adopted, see [surfaces](../tech/surfaces.md#evaluated-and-not-adopted)); drag actions for the mouse; a read-only view of a locked session; other `tui.*` settings; and a one-time notice that there is no sandbox.
- Dependencies: the agent loop, plugin registry, frontend and slash-command contributions, and session store.

## Session persistence and resume
- Serves: resume after crash or close.
- Independent test: start a headless task against a scripted model, kill the process during a command, then `servo run --resume` continues the stored session with every message before the kill plus an interrupted marker; `servo session resume` shows the same session in the frontend.
- Description: every session, except one of `servo run --no-session`, is saved continuously and can be listed and resumed from the terminal UI or headless mode.
- Acceptance criteria:
  - Every committed message, command, and result is saved as it happens, not at exit.
  - A killed session resumes with all completed messages; an in-flight command or model reply is marked interrupted.
  - `servo session ls` lists sessions with their title and last activity, adds the directory under `--all`, and emits the whole record — start time included — under `--json`.
  - `servo run --resume` with no id resumes the most recent session a person started in this git checkout, or in this directory outside one; a child session a plugin started is never chosen and resumes by its id while the session that started it is still stored.
  - A session killed while a plugin's child session was working resumes cleanly: the resume stops what the child, and any session below it, left running, says so in the log of the session it resumed and in the result of the call that was waiting, and closes the turn each of them left open, so none of them lists as active forever, except a session another process holds: that one is left to its holder, the resume says so, and it does not claim the session's work stopped.
  - A session open in one Servo process cannot be written by another at the same time.
- Inputs: none beyond normal use. Outputs: stored sessions.
- Business rules: sessions are kept until the owner deletes them. One of `servo run --no-session` is deleted when the run ends.
- Edge cases: the final saved record is partially written → dropped on load with a notice; the session log cannot be written, as on a full disk → the session says so and ends, naming the command that resumes it.
- Dependencies: the agent loop.

## Inspectability
- Serves: see what the model sees.
- Independent test: after a scripted session, the stored log reproduces each request exactly as sent, verifiable against a fingerprint recorded at send time; with tracing enabled, a local trace collector receives a trace with session, turn, model call, and command spans.
- Description: the exact model traffic is recorded; traces can be exported.
- Acceptance criteria:
  - Each request to the model can be reproduced byte-for-byte from the session log, and each parsed reply is stored alongside the request that produced it. The stored reply is Servo's parsed reply, not the original provider wire bytes; raw wire bytes and SSE frames are not stored, and no surface claims otherwise.
  - Credentials never appear in logs or traces.
  - Traces are off by default and turned on by setting an endpoint in configuration.
  - Message contents are excluded from traces unless explicitly enabled.
  - `servo session inspect --system-prompt` prints the exact rendered prompt, with the command index and per-contribution sizes, and `/inspect` in the terminal UI shows the prompt the session was sent, each contribution under its name.
  - `/inspect` in the terminal UI shows every step of a session and of its agents, with what each cost and how long it took, what was asked and allowed, and what was sent to the model for it. The records behind a step are shown laid out and exactly as the log stores them, naming one the log cannot give rather than drawing it empty.
  - `servo session inspect request <session> <seq>` reproduces one stored request byte-for-byte, compares it with the fingerprint recorded when it was sent, and prints the body only when the two agree. It refuses — naming the missing blob, an encoder version this build cannot replay, the event that is not a request, or the fingerprint or length that differs — rather than presenting an unverified body as exact, and it reads a session another process owns without taking its writer lock.
- Inputs: configuration. Outputs: session log, traces.
- Business rules: everything stays local unless the owner configures an export endpoint.
- Edge cases: trace endpoint down → session continues, one warning.
- Dependencies: the agent loop and event store; the slash view also needs the TUI.

## Background jobs
- Serves: interactive session, headless task.
- Independent test: in a scripted session the model starts a background job that sleeps and prints, lists jobs, reads its output, and stops it.
- Description: the model can start a command in the background and later list jobs, read output, and stop them through a built-in command.
- Acceptance criteria:
  - Starting a background command returns immediately with a job id.
  - The model can list jobs with status, read output, and stop a job.
  - Jobs still running when the session ends are stopped.
- Inputs: commands. Outputs: job ids, job output.
- Business rules: implemented as a built-in plugin that can be disabled.
- Edge cases: a job produces unbounded output → stored output is capped and the cap is reported.
- Dependencies: the executor, plugin registry, and session lifecycle hooks.

## Checkpoints and undo
- Serves: interactive session.
- Independent test: in a scripted session inside a git checkout, the model runs `bash` calls that change a tracked file and add a new one; the person types `/undo`, sees both files under the first row, restores it, and sees the tracked file back as it was, the new file gone, and a report naming both. The next message to the model carries a note saying what was restored, and `git status`, `git log`, and `git stash list` in the checkout are the same as before the session.
- Description: the session keeps a restore point for each change it makes to the checkout, in a git repository the session owns, and `/undo` puts the files back to the state before a chosen change, says what it did, and tells the model.
- Acceptance criteria:
  - A `bash` call that changes the checkout records one restore point. A call that changes nothing records none.
  - `/undo` lists the restore points newest first, under the prompt they came from, each with a label (the call's description) and its age. Before anything is restored, it shows every file that going back to a point changes, what becomes of it, and its changed lines. Esc changes nothing.
  - Confirming a restore point puts every file the change touched back as it was before the change, and prints which files were changed back, which were re-created, and which were removed, at most 20 of each followed by a count of the rest.
  - A file the model deleted is re-created, and a file the model created is removed.
  - Ignored files are never captured and never touched: an ignored file the model changed or deleted is left as it is, and a restore never writes one.
  - A file matched by `checkpoints.exclude` is treated the same way, even when the checkout tracks it, and a file that starts being ignored or excluded after a restore point was recorded is left alone when that point is restored.
  - Changes made between calls, by the person or by anything else, are recorded as a restore point of their own before the next call's, labelled "Changes since the last checkpoint". An `/undo` records the current state first, and the report names any outside change it reverted and how to bring it back.
  - An undo is itself a restore point, so a second `/undo` that picks it brings everything back.
  - At most `checkpoints.max_history` restore points are kept (default 50). The first one since the person's latest message is kept beside them. Recording one past the cap drops the oldest of the rest, and a dropped point's content is reclaimed when the session ends. The oldest point kept still restores.
  - The checkout's git history is untouched: no ref, index, `HEAD`, stash, reflog, or config entry is written, so `git status` and `git log` read as they did before.
  - Outside a git checkout the plugin warns once per session that checkpoints are off, and records nothing, so `/undo` has nothing to restore.
  - `/undo` says when there is nothing to undo yet. It is refused while a turn is running, and when the plugin's hooks have been switched off for the session by a failure, because the model could not be told what the undo moved.
  - A restore point's label is the call's description with anything the session redacts removed, and never the command.
  - The next message the person sends carries a short note of what an undo restored, once, and not again after it.
  - A restore that cannot be completed leaves the checkout as it was before the attempt and says so, and a restore point whose content is gone is refused with nothing changed.
  - A resumed session lists the restore points it already had; a fork starts with none.
- Inputs: `bash` calls, files in the checkout, `/undo`, the picked row. Outputs: restore points, the printed report, files on disk, the model note.
- Business rules: implemented as a built-in plugin that is on by default and can be disabled (`checkpoints.disabled`); its settings are `checkpoints.max_history` (integer 1 to 1000, default 50, user config only) and `checkpoints.exclude` (gitignore-style patterns, default none), and anything else stops startup naming the key. It restores files, not the conversation: `/fork` rewinds the conversation. The restore points live in the session's plugin state directory, which sandboxed commands cannot write.
- Edge cases: a nested repository or submodule is not captured at all, so a change inside one is no change, and it is left alone; a symlink and a file's executable bit round-trip; a restore that would write over something no restore point holds (a directory holding ignored files where a file must return, or an ignored file whose content differs from what would be written) is refused, naming it, rather than lose it; an interrupted call runs no `ToolAfter` hook, so what it changed is recorded as a change since the last checkpoint when the next call is about to run, or when `/undo` finds no restore point yet and records it to be picked; a huge non-ignored file stays on disk until its point is dropped and the session ends; a child session records nothing of its own; an object the checkout's own `git gc` pruned makes that point refuse to restore.
- Dependencies: the plugin hooks and session state directory, the session lifecycle, and the terminal UI for `/undo`; the executor's protection of the state directory when it is the `macos` executor.

## Evaluation and test harness
- Serves: run the benchmark subset; protects every other journey.
- Independent test: the benchmark runner runs its fixed tasks with Servo and with OpenCode, both with one model, and writes the score, tokens, cost, and time of each attempt.
- Description: an offline suite drives Servo against a scripted fake model; a benchmark runner runs Servo headless inside standard benchmark task containers.
- Acceptance criteria:
  - The offline suite never calls a real model and runs on every change.
  - The offline suite covers acceptance criteria that do not need a human as their features land.
  - The benchmark runner uses a fixed task list, fixed per-token prices, and non-streaming responses so runs are comparable.
  - Results include per-task pass/fail/errored, tokens, cost, and wall time.
- Inputs: model and credentials for benchmark runs. Outputs: results files.
- Business rules: benchmark runs use a key from the environment, never a stored login.
- Edge cases: task container failure → errored, excluded from the pass rate.
- Dependencies: the benchmark runner needs the headless command. Offline acceptance coverage grows with the delivered features.
