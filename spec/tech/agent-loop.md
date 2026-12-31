---
type: Technical Spec
title: Agent loop
description: The fixed agent loop, the bash tool, progressive command disclosure, and how the system prompt is assembled.
tags: [spec, tech, agent-loop]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }
---

# Agent loop

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0001](../adr/0001-single-bash-tool-progressive-disclosure.md), [ADR-0003](../adr/0003-fixed-loop-drivable-sessions.md), [ADR-0005](../adr/0005-process-per-session.md)

The loop is fixed and the model sees one tool. Everything else the model can do is a command reached through that tool, disclosed progressively because the index is prompt the model pays for on every request.

## Process model

One Servo process per session ([ADR-0005](../adr/0005-process-per-session.md)). A terminal is not in it: it is a
client of the session's [host](detached-sessions.md#how-it-is-split). The process contains:

```mermaid
flowchart TB
  subgraph servo process
    FE[Session connection<br/>or headless run] -->|SessionHandle| SM[Sessions]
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
  - A `send` that opens the next turn returns only once its `turn.started` is committed, so a command the surface records after awaiting it lands inside the turn. A `send` while a turn runs queues and returns once the message is in the log, so a person can type ahead; the queue drains one turn at a time. An `Input` with `front` goes ahead of what is queued.
  - A `steer` while a turn runs delivers the input to that turn instead of queueing it, and answers `Delivery::Steered` with the turn's id. The turn owns an inbox that is open from the moment the task picks it up until it decides its last reply, or, when it ends without one, until just before its `turn.finished` is committed; the task offers the input to it, and an inbox that is shut hands the input back, so the same call answers `Delivery::Queued` with a turn of its own. A `steer` on an idle session is that second case. The two answers are one atomic decision rather than a check followed by a send, so there is no moment at which an accepted input is never read.
  - An `Input` can carry files, whether it is sent or steered. The handle checks and stores them before the input is queued or offered to the inbox, because the running turn holds the session and the sender lets go of the input once it is acknowledged: it reads the model and blob store the session publishes for a fork, which a model switch or a reload changes only between turns. A refused file is an `Error::Invalid` and nothing is delivered. The task that owns the session checks them once more before it answers, against the model it has then, so a switch that landed while they were stored refuses the input rather than queueing it. A switch that lands later, while the input is queued, does not refuse it: the message is recorded with its files, and the request has a note in place of one the new model does not take.
  - An `Input` can say where a person typed the name of a file or a skill (`expand`). The handle checks that each range holds a name, and that the session has the skill, before it takes the input. What they name is read when the turn begins, after the provider is prepared and before the `user_message` hooks run, or for a steered input when the turn takes it. It is read on the blocking pool and stops when the turn is interrupted ([names in a message](sessions.md#names-in-a-message)).
  - An input that waits can be taken back (`take_queued`), from the queue or from the inbox. The handle takes it itself, under the lock the queue, the inbox, and the list `queue.changed` tells share, so what is listed can be taken, and a caller that goes away never loses a message on its way. A steered input stays in the inbox while its `user_message` hooks run. Taken back then, it never becomes a `user.message`, and a turn that went on only to read it ends as completed without asking the model again.
  - Input accepted by a turn that ends before reading it, because it was interrupted, failed, or stopped, is not lost: the task takes what is left in the inbox and queues it as turns of its own, in the order it arrived and ahead of the turns queued behind the one that ended. It does so once the `turn_end` hooks have run, or before that when an `Input` with `front` arrives, which goes ahead of them. Each move broadcasts a transient `steering.requeued { from_turn, turn_id }` when the new turn is decided, so a watcher that was told `Delivery::Steered(old)` learns its turn changed without matching text in a later message. They are counted before the ending turn's count is released, so a `wait_idle` is never told the session is idle between the two. A close leaves them, like the rest of the queue, [unsent in the log](sessions.md#messages-that-wait).
  - `set_model` waits for the turn to end, because switching mid-turn would change the model under a request already sent.
  - A command for the person (`run_shell`) runs in the same task, beside the turns, when the session is idle and nothing is queued, and counts as busy while it runs: the task keeps answering the mailbox, so an `interrupt` stops it, a `send` queues behind it, a `set_model` waits for it, and a `reload` or a second command is refused. It is not a turn: no `turn.started`, no model request, no hook around it, and it ends with a `shell.finished` that folds to a user message ([executors](executors.md#person-run-commands)).
  - An `ask` is answered by the turn it starts: its answer when the turn finished, its error when it did not. A turn that failed after the model had already said something is a failed turn, so the text it stopped at is not handed back as an answer the asker could take for one.
  - `interrupt` cancels the turn in flight and is a no-op when nothing is running, so a cancel key lands the same way whatever the session was doing.
  - `end` cancels the turn too: a frontend closing a session is not asking for its answer. Ending also stops the plugin commands still running and shuts the children down first, because a child left behind is a `session_end` hook that never ran, and a command left behind outlives the log its result would be written to.
  - An `end` that arrives while a turn is finishing is answered before the turns already queued: a frontend that closed the session is not asking to start another one, so what is queued is left [unsent](sessions.md#messages-that-wait) rather than run. A close deferred behind the turn that is running marks the session over before that turn's last idle count is released, so a `wait_idle` woken by the release is told the session ended instead of being handed the turn the close was waiting for. A close still in the mailbox when the turn finishes counts the same way: the turn's completion and the close can be ready at the same moment, and the one that ends the session is not whichever the loop happened to read first. Whatever else ends the session while a close waits, such as an interrupt that ends it, an unwind, or the last handle going away, answers that close with how the teardown went.
  - An unwind on the way through a turn — a plugin's provider panicking, say — is caught at the loop boundary and ends the session as `error`, so the teardown below runs rather than the task dying with its children still working. Child sessions have their own driver and the same boundary: an unwind in a child's provider, executor, or policy abandons its open turn, ends the child with `EndReason::Error` so its `session.end` hooks run and its writer and dispatcher are let go, and reports the failure through `Children::shutdown` rather than letting the task die and swallowing its `JoinError`. The turn the unwind was inside is finished first, as `error` with the calls its last reply announced answered, because the turn is what the loop outside it no longer knows: left open, a later resume would read it as a person interrupting the session and invent the results. The calls are the ones the log was handed, not the ones the transcript holds: a sink that panicked on the `model.response` it was given unwinds between the commit and the transcript entry, so the reply is carried from before that commit rather than read back out of a transcript that never got it. That reply's calls are answered whatever the transcript holds, because the results in it belong to the reply before it: a provider may reuse a call id, and the old result for that id already answered the old call. The same reasoning fixes which side of a commit the state moves on. The open turn is set before `turn.started` is committed and cleared before `turn.finished` is, so a sink that records either and then panics leaves the turn on the side that matches the log: opened, it is closed here as `error`; closed, it is not closed a second time and turned from what it was into an error. A `tool.finished` is in the transcript before it is committed, so the result the log has is one the transcript has too, and the abandonment does not synthesize a second for the same call. Finishing it starts by settling the command records the turn's call wrote, the way a resume settles a Servo that was killed: unwinding drops the turn's future, and a dropped child handle does not stop the group it started, so a command that was running would otherwise go on writing to the workspace while the session said the turn was over. A record that will not settle emits `session.warning{code: commands.left-running}` rather than closing quietly over a command that may still be running. A panic that escapes the teardown itself is still covered by the guard that releases the frontend's stream and its waiters.
  - A close before the first turn has nothing to tear down: no `session_end` hook ran, the dispatcher the session's commands run on is left listening, and its trace is left open, so a session that was closed before it started can still be used and a resumed trace keeps its session parent for later turns.
  - The task ends when the last handle goes. A turn still running at that moment is cancelled instead of run to completion: nobody is left to read the answer, and the alternative is a session that outlives every reference to it.
  - `snapshot` folds the events already committed rather than reading the session, for the same reason: the session belongs to the turn.
- Events fan out on a `tokio::sync::broadcast` channel to frontends, plugins, and the tracing exporter, in this order: the log write, then the committed-event record and the broadcast, then the sink that draws. A frontend therefore never sees an event the log does not have, and one that refuses an event it is handed, or unwinds on it, costs the drawing rather than the event: the record and both ways of reading it back still have it, and a subscriber that names the last `seq` it saw is replayed everything committed since before the live tail starts — so a surface that was away learns how much it missed instead of losing it. A subscriber that falls further behind than the buffer holds is replayed the committed events it lost — never one at or before the cursor it named, which the replay already answered — and told only the remainder as dropped, because a delta has no log to come back from and saying nothing was lost when a delta was is the one answer that cannot be right. A refusal is not the log's failure either: only the durable write can fail a commit, because the emitter latches the first error it is handed, so a frontend whose writer is gone would otherwise stop the session recording its own end. An unwind still ends the session, and the fanout lets go of the sink before re-raising: the teardown that follows a caught unwind writes through the same fanout — the results for the calls the abandoned turn announced, then the turn's own finish — and those writes are outside the guard the turn's unwind was caught in, so a sink still installed there would panic again and take the task, the children it spawned and the session's end hooks with it. `Fanout::release` drops the forward sink for the same reason the log goes with it: a surface that still holds a handle must not keep a writer, or whatever it flushes on the way out, alive past the session that drew through it. OTLP tracing is a non-fatal observer attached to the emitter, not a durable `EventSink`: it observes committed events after the log write succeeds, never on the commit path, so a full export queue, a stalled collector, or an exporter failure cannot delay or fail a session. The first export failure latches one fixed `telemetry.export` warning for the process, delivered through the ordinary warning path only to a session whose log is visible (not a discard-emitting child, which leaves the claim for a visible session or the shutdown stderr fallback), and later spans are dropped without retrying. A claim is owned by one commit until consumed or released after a failed write.
- Child sessions are more session actors in the **same** process. Persisted children have their own event logs in sibling session directories, with lineage recorded in metadata and events (see [filesystem layout](sessions.md#filesystem-layout)). An ephemeral fork (`/btw`, `F55`) is one more session actor with no persisted log: its events and blobs are in memory and it ends when its last handle drops (see [Ephemeral forks](sessions.md#ephemeral-forks)).
- The dispatcher server is one Unix socket per session that hosts commands, not one per process. A session a plugin starts is an ordinary session in the same process, and it gets its own dispatcher, its own socket and its own 256-bit token when it hosts commands of its own, so a shim a child runs reaches that child's session handle and never the parent's socket; a child with nothing to host gets no socket at all. Shutting a dispatcher down stops its listener first, then cancels the commands it started; each gets a bounded grace to stop its own child work and record its completion before its future is aborted, and the socket is removed only once they are quiet, so a command a frontend asked for is never killed after the log it reports to has gone. A shell command and a plugin-contributed external command both run under the same process supervisor, which owns their process group and guard record, stops and reaps the group on cancellation or drop, and reserves guard names from one per-directory sequence.
  - Admission and the record of what is running are one decision: an invocation claims its place before its `command.invoked` is written and before its task is spawned, under the same lock a shutdown closes the door with. An invocation that arrives after the door has closed is refused rather than admitted, so a wait that finds nothing running is not one an invocation can slip in behind and outlive the session.
  - A command that will not stop is reported, not passed over: the wait has a 5s grace period for a plugin blocking its own thread, and a shutdown that outlasts it returns the count of invocations that never recorded a completion. The session's teardown carries that failure to `close()`, so a session whose log was cut short does not close as though it were whole.
  - Invocations run on a runtime of their own, because the session's is the one supervising its close: the deadline above and the watcher that answers a termination signal are futures on it, and a command that blocks its thread would stop them being polled at all. A session a command starts is not driven there. The child's driver, and the dispatcher supervising it, are spawned back on the runtime the process's registry of children was made on, which is the frontend's — a child left on the invocation runtime would be starved by the blocking command that started it, and the parent's shutdown would wait on a driver nothing polls.

## Agent loop

The loop is fixed ([ADR-0003](../adr/0003-fixed-loop-drivable-sessions.md)). Plugins change behavior only through hooks, the context policy, the provider, the executor, and commands.

A session is a session because it holds a message, so `session.created` is written when it is first used rather than when it is opened, and it is the first record in the log: a fold that meets a link or a command before the record naming the session has nothing to attach it to. Two things reach that point — a session's own first turn, and a command spawning a child from inside it, which can happen before any turn has — and only one record may be written, since a second identity is as unreadable as none. The record and the latch that guards it are therefore shared between the session and the handle a command spawns children through: a session that is only ever spawned from still logs its `session.created` first, and the turn that follows finds it written instead of writing it again. A handle whose session has not been opened has no record to write, so a spawn from one is refused rather than linked to a session the log does not name. The latch is published only once the write has landed, and both the record and the latch sit behind one lock held across that write, so an owner that did not write the record appends nothing until the log names the session. A model switch made before the first turn takes the same lock: it either lands in the record, because no commit has read it yet, or follows it as `model.changed`, never between the two.

```text
on session start (the first send, since a hook is async and a constructor is not):
  hooks.session_start
  emit session.created               (once, by whichever use gets there first)
on user input:
  hooks.user_message(&mut input)  -> Continue | Stop(reason)   (a person's input only)
  hooks.turn_start(messages)      -> Continue | Stop(reason)
    (Stop at either point commits no user.message: the turn gets turn.started and
     turn.finished{stopped, stopped_by}, and the model is never asked. A cancel
     that lands while either hook runs commits no input and ends the turn
     interrupted the same way, with no model request. What the harness itself says is
     committed all the same, for the next turn to read, because nobody says it again)
  emit user.message          (attached files first, then the text; each file was checked and
                              stored before anything was committed, and a refused file leaves
                              the log as it was)
  emit turn.started
  turn:
    deliver steered input, one message at a time, in arrival order:
      hooks.user_message(&mut input)  -> Continue | Stop(reason)
        (Stop commits nothing for that input and ends the turn stopped; what waited
         behind it stays in the inbox for the task to queue. A cancel that lands
         while the hooks run puts the input back as typed instead of committing it)
      emit user.message{steered: true}
    messages = context_policy.view(conversation)
    req = ModelRequest{ system_prompt, messages, tools:[bash], params,
                        reasoning_effort: Option<ReasoningEffort> }
    hooks.model_request(&mut req)  -> Continue | Stop(reason)
    validate req.reasoning_effort against the model profile and encoder
      (a refusal fails the turn without sending a request)
    leave out each attachment the model is declared not to take, in place of a note
      (one `attachments` warning per turn; what `messages_blob` records is what is sent)
    req.media = the bytes behind every attachment the messages cite, from the session's
      copy or read back from the blob store and checked against their hashes
      (a blob that is gone or altered fails the round before the model is asked)
    wire = provider.encode(req); emit model.request{hash, recipe}
    resp = retry(provider.send(wire)) streaming deltas to broadcast (not persisted;
      a delta is text, a reasoning step, or a tool call being written — a surface
      draws all three so a turn that has produced nothing yet is still moving)
    last = resp.tool_calls is empty and the steering inbox could be closed empty
      (decided before the reply is committed, so that committing it is what makes it
       the last: an input offered after this point queues as a turn of its own, and
       one accepted before it keeps the turn going. A reply with calls is never last.)
    hooks.model_response(&resp)     (read-only, before the reply is committed)
    emit model.response{blocks, usage, reply_sha256}
    (a reply that breaks off commits the text it did produce, then fails the turn)
    if resp.tool_calls is empty:
      if last: emit turn.finished(completed); return
      goto turn    (the steered input accepted before the decision is answered in this turn)
    for call in resp.tool_calls (sequential, in order):
      args = parse(call)          -> on error: tool result "invalid arguments: …"
      hooks.tool_before(&mut call) -> Continue | Deny(reason)
        (Deny => emit tool.vetoed; no tool.started, nothing runs, and the result the
         model reads is "Not run: <reason>")
      emit tool.started
      out = shell_manager.run(args, cancel), streaming to broadcast (tool.output)
      if out failed on its own and the sandbox refused something:
        emit approval.requested{approval_id, call_id, kind, detail}
        decision = a permission_request hook, else the person, else the headless policy
        emit approval.resolved{approval_id, decision, by}
        if allowed: out = shell_manager.run(args with the grant, cancel)   (once)
        lead out's text with a bracketed note about the refusal
      hooks.tool_after(&mut out)
      emit tool.finished(out)     -> becomes the tool result message
    goto turn
on session end (the frontend's call, once, only if the session started):
  children.shutdown()   (each child's session_end hooks, between turns)
  stop_commands()       (plugin invocations still open record command.finished)
  hooks.session_end(reason)
on interrupt (Ctrl-C / SessionHandle::interrupt):
  cancel token fires: HTTP stream aborted, running command's process group signalled
  a hosted command the call is running is stopped too, which drops the child turns it awaits;
    each child's own dispatcher does the same for its turn, at every level; a pending owner
    question is recorded question.resolved{cancelled} and no answer is synthesized
  partial assistant text kept (marked interrupted); incomplete tool calls dropped
  complete-but-unexecuted tool calls get synthesized results "interrupted by user"
  emit turn.finished(interrupted)
```

- Each hook receives a scratch copy of the event and its changes are committed only on a valid `Continue`, `Stop` where the point allows it, or `Deny` at `ToolBefore`; a fault or cancellation drops the copy. A fault follows the hook's fault policy: gating points (`TurnStart`, `UserMessage`, `ModelRequest`, `ToolBefore`) default to `FailClosed`, keeping the hook active and turning the fault into `Stop` or `Deny` with reason `the hook faulted: <message>`, while observer points default to `FailOpen` and turn off only that hook for the rest of the session. A fail-closed hook at a non-gating point discards its change and continues; a hook that overrides `FailOpen` on a gating point only observes, and `RedactionHook` overrides to `FailClosed` everywhere. The first fault per plugin emits one `plugin.error{plugin, point, message}`. A cancellation while a hook runs is not a fault: it discards the change, emits nothing, and the caller's cancellation check ends the turn. This is [ADR-0044](../adr/0044-hook-fault-policy-and-staged-events.md).
- A command the sandbox refused can be asked about and rerun once inside the same call, which keeps one result ([executors](executors.md#escalation-on-denial), [ADR-0018](../adr/0018-sandbox-escalation-in-the-tool-path.md)). An interrupt while the request is pending denies it.
- A hosted command on an owner-capable surface can ask the owner one question through `CommandIo::ask_question` ([ADR-0035](../adr/0035-owner-questions.md)). The request carries the question text, an optional single-line title, and optional distinct one-line choices with a `multiple` flag; a multi-select question requires choices, and can start with some of them selected. Each choice can have a detail, shown while the owner is on it. [Several questions, a recommended choice, previews, and a question that waits](questions.md) are specified apart. The dispatcher validates the request, redacts the question, title, choices, and details, and validates again before committing. The core `ask-user` command does this: the `bash` call stays alive while the owner types or chooses, the per-call deadline is paused (ref-counted, with no timeout on the question itself), and `question.requested`/`question.resolved` are recorded on the separate question plane. An answered question reaches the command as its stdout and then the call's ordinary tool output; a declined question, unavailable host, or blank answer makes the command fail with stderr and no stdout. A free-form question accepts only `Answered(String)`, with a non-blank answer unless the request sets `allow_blank`, which `ask-user` never does and MCP elicitation does for a text field with no minimum length; a choice question accepts only `AnsweredChoices { choices, context }` — exactly one offered choice for single-select or one or more distinct offered choices for multi-select, plus optional non-blank additional context. The owner can also answer a choice question of `ask-user` with `context` alone, in their own words, and the output then says that no choice was picked. `ask-user` prints choices joined with `\n` and, when context is present, appends a blank line, `Additional context:`, and the raw context. The question is neither an approval nor a grant: the sandbox escalation path above is unchanged, and an interrupted turn cancels the question and stops the shell.
- The loop has **no built-in spend limit**. The `budgeting` plugin (`F12`) uses `turn_start` and `model_request` to return `Stop`. The stop ends the turn and adds nothing to the transcript, so the model is never told its budget. The turn the caller is handed (`Turn`, and the `TurnOutcome` a frontend waits for) names the plugin that stopped it, with what the stop was for and how to go on, as the log's `turn.finished` does, so a headless run exits by the stop's kind and never by the plugin's name: `limit` exits `4`, `hook_fault` exits `1`, and any other stop exits `0`.
- A text-only reply ends the turn, as in FreeHand. There is no "are you done?" nudge. A configured `pre_turn_end` hook can keep the turn going, up to five times ([ADR-0102](../adr/0102-hooks-that-steer-the-model.md)). Where one is configured, whether a reply is the last is decided after it answered.
- A command's output reaches the frontend while it runs, as transient `tool.output` events, and never enters the log: `tool.finished` carries the call's inline result, which is what the model reads, so recording each piece would write the same text twice. The live pieces and any spilled `outputs/bash-<n>.txt` file pass the host redaction boundary. That result is the head and tail the inline limits allow, plus a marker naming what was left out and, when the output was cut or binary, the `outputs/bash-<n>.txt` file that holds the saved output, named through `$SESSION` so the model can read it back without an absolute path, so the log never holds the full text of a spilled call. Output is counted and spilled incrementally while the command runs, so no buffer holds the whole stream: the inline view keeps bounded head and tail rings, the spill stops saving at `bash.max_output_bytes`, and redaction of the spill is streamed with a bounded hold-back rather than rescanned on every read. Pieces are coalesced by the shell — held for up to 50ms or until 16 KiB, whichever comes first — so a command that writes fast does not flood a frontend and one that writes slowly still shows what it wrote. A character split across two reads is held until it is whole rather than drawn as a replacement mark, and bytes that never become one are replaced when the call ends. A frontend that misses pieces loses nothing that matters: what the log records of the call is in `tool.finished`, and the full output of a spilled call is in the file that result names. Output a stopped command writes on its way out — a trap that cleans up and runs out the whole grace period — is read while the stop runs rather than after it, so the last thing a command says is drawn when it says it and not when the call already has its answer.
- `finish_reason == "length"` with no tool calls ends the turn with a warning event. Continuation is the model's or the user's choice.
- A refusal, a content filter, or an ending the loop does not know commits a named warning and the turn completes (`S418`, `S423`). A `refusal` ending (the reply's text is the refusal the endpoint gave) commits warning `refusal`. `content_filter` commits warning `content_filter`, and any other ending outside `stop`, `length`, `tool_calls`, `refusal`, and the `error` a broken stream is recorded with commits warning `finish_reason` naming the ending. Calls in such a reply still run, as they do today, and `length` keeps its own warning above. The ending is never silent.
- A reply's served-by record is compared with the request (`S420`). A served model that is not the requested one commits warning `served_model` naming both, once per distinct served value per session; equal ids, a tag (`@...` or `:...`), and a build number of at least three digits after `-` count as the same model, on either side ([providers](providers.md)). A `system_fingerprint` different from the previous reply's commits warning `prompt_cache` unless the caching mode is `none`, once per distinct new fingerprint per session, so backends that alternate are not reported on every reply; the previous fingerprint is in memory only and a model switch or a reload forgets it, so the first reply after either, or after a resume, has nothing to differ from. Neither stops the turn.
- A deprecated `function_call` ending is recorded as `tool_calls` (`S422`): the model made a call, and the transcript uses servo's word for the ending rather than the endpoint's older one.

## Bash tool

The only tool the model sees ([ADR-0001](../adr/0001-single-bash-tool-progressive-disclosure.md)).
`shell` names a [named shell](named-shells.md).

```json
{
  "type": "function",
  "function": {
    "name": "bash",
    "description": "Run a bash command. Returns `exit=<code> <duration>`, then stdout and stderr merged.\n\nEach call is a fresh `bash -c` in the session cwd, with no stdin: nothing persists between calls, so chain dependent steps with `&&`. Calls that share a `shell` name keep their folder and exported variables, but not functions or aliases. With `timeout`, the command's process group is killed after that many seconds. Without it, a command still running after 120 seconds goes on as a background job, and you are woken when it ends. Long output is cut in the middle, and the marker there names the file that holds all of it.",
    "parameters": {
      "type": "object",
      "properties": {
        "description": { "type": "string", "description": "What the command does, in one plain sentence of about 5-10 words in the user's language, who often reads it without the command. Active voice, no flags or paths. For example, git status -> \"Show working tree status\"." },
        "command":     { "type": "string", "description": "Bash command to run." },
        "dir":         { "type": "string", "description": "Existing directory to run in: absolute, `~`, or relative to the session cwd. Default: the session cwd." },
        "timeout":     { "type": "integer", "description": "Seconds before the command is killed. Omit to let a long command go on as a job." },
        "shell":       { "type": "string", "description": "Name of a shell to share, such as `py`: lower-case letters, digits, `-`, `_`. Omit to start clean." }
      },
      "required": ["description", "command"]
    }
  }
}
```

The parameters are listed by how often a model needs them, with `description` first. A model tends to write its arguments in the order they are declared in, so a person can read what a long command does while the model still writes it. The order reaches the model on every provider API, and so does the order it wrote its own earlier calls in ([ADR-0118](../adr/0118-a-tools-parameters-keep-their-order.md)). A model that writes `command` first is served the same, only later. The seconds that the description states are `bash.default_timeout_s`, no higher than `bash.max_timeout_s`. In a session without the `job` command the text says instead that the process group is killed after `timeout` seconds, and `timeout` states the default.

`description` is required: a person reads it instead of the command, so it is also the one arg recorded in `tool.started` and shown by a frontend. A missing one is a model error, not a default, because a label the model did not write says nothing about what it is doing.

The timeout argument is `timeout`, not `timeout_s`: the unit belongs in the description, where it costs nothing and is read by the model, rather than in a name the model has to decode. The `tool.started` event records it as `timeout_s`, matching the config keys that also name their unit.

The bash tool's mechanics — one fresh process per call, `timeout`, truncation and the full-output path — live in the tool description, not the system prompt. The model reads the tool definition when it decides how to call the tool, and the prompt stops paying for what that definition already says.

`dir` is a bet to measure, not a settled feature: it costs about 35 tokens of schema and one more way to name a path the model can get wrong. The first benchmark run records how often it is used on tasks that need a second directory, and whether dropping it changes the pass rate. If a `cd` in the command or a plain absolute path does the same job, `dir` is deleted before the tool surface is frozen.

**Semantics**

| Concern | Behavior |
|---|---|
| Fresh call (no `shell`) | `bash -c <command>` in a new process group. The cwd is the session's workspace root, unless `dir` names another one. stdin is `/dev/null`. stdout and stderr are merged into one pipe. |
| Named call (`shell: "x"`) | A fresh `bash` that starts with the folder and exported variables the last command in `x` left, and reports its own when it exits ([named shells](named-shells.md)). The result header gives the shell and its folder. |
| Shells per session | At most 8, kept in memory. A ninth replaces the one used longest ago. |
| Timeout | A call with no `timeout` goes on as a [background job](long-commands.md) after `bash.default_timeout_s`, in a session that has the `job` command. Any other is stopped at its limit. `timeout` is clamped to `[1, bash.max_timeout_s]` (default max 3600). To stop a command: SIGINT to the process group, a 2s grace period for `bash` to exit, then SIGKILL to the group. The SIGKILL is sent as soon as `bash` exits, because what it started in the background ignores SIGINT. An interrupt stops a command the same way. |
| `dir` | Resolved once, before spawn: a value starting with `/` is used as given, `~` and `~/…` expand to the user's home directory, anything else is joined onto the session cwd, and `~user` is left literal. Expansion makes the result depend on `$HOME`, which is acceptable because `tool.finished.cwd` records the path that was actually used. The path must exist and be a directory, otherwise the call fails without running anything, so a typo cannot quietly run in the wrong place. |
| Processes left behind | A call of the model's that runs `nohup`, or sends something to the background with `&` and has no `wait`, `kill`, `pkill`, or `killall` later in the line, is not run. The model is told to use `job start` or to add `wait` ([ADR-0119](../adr/0119-a-call-leaves-no-process-behind.md)). A trap or a function that waits or kills counts wherever it stands, and `kill -0` and `kill -l` do not count. What `job start` starts is not looked at, because Servo keeps track of it. The rule needs the `job` command, so without the jobs plugin nothing is refused. It reads the line as the [permissions](permissions.md) do, after the hooks and before the permissions. A line that cannot be read whole is refused only for `nohup`. A command that a person runs is never refused. |
| Detached children | A call completes when the `bash` process exits. It does **not** wait for pipe EOF. Output is drained for 100ms, and past that while reads still find something, up to 32 of them. Then the reader detaches, so `cmd &` does not hang the call. |
| Output | Bytes are decoded as UTF-8 lossily. Output with more than 1% NUL or invalid bytes is classed as binary and replaced by `[binary output, N bytes]`. |
| Escapes | A terminal acts on escape sequences and reads the words between them, and the model has no terminal, so the inline result carries the words: `ESC [ … m` (colour, weight, underline), `ESC ] … BEL`/`ESC \` (titles and device replies), other sequences, and the control characters that move a cursor instead of drawing one — `\r`, `\0`, `\a` — are stripped from the text, and a sequence cut short by the end of the output takes nothing after it. `\n` and `\t` stay, because they are the line and the columns of the text. Stripping happens in the model's copy only: `output_bytes` and `output_lines` keep describing what the command wrote, the spill file keeps the bytes it received, and a frontend still gets the raw text while the command runs so it can draw the colour rather than the sequence. A result the loop wrote itself — the shell refusing a directory that holds a carriage return, an argument that will not parse — is stripped the same way for the model's copy while the log keeps the text as it was made, so a resumed transcript is the one the live one carried and a replayed request matches the bytes sent. |
| Truncation | The inline limit is 16 KiB **or** 400 lines, whichever comes first. Truncated output keeps a 40% head and a 60% tail. The marker is `[… N lines / M bytes omitted; full output: $SESSION/outputs/bash-<n>.txt]`. The full output is streamed next to the log as `outputs/bash-<n>.txt`, counted from 1 and never reusing a number, so a result's file keeps holding what that result saw; it saves at most `bash.max_output_bytes` (64 MiB by default), after which bytes are still counted for the result but not written, and the marker adds `; full output save capped at <bytes> bytes` after the path. A spill that fails while running or finishing removes its partial files and reports `full output could not be saved: <error>` instead; the marker names it through `$SESSION`, which the same shell expands, so the model reads the file back by copying the marker into its next call. The counts in the marker are the command's own totals, not what survived the limit. When the full output cannot be stored, the same marker carries the reason instead of a path (`[… N lines / M bytes omitted; full output could not be saved: <error>]`, or the same suffix on `[binary output, N bytes…]`): the command still ran and still exits as it did, and the model is told the full text is gone rather than being pointed at a file that is not there. |
| Environment | The user's environment, minus every variable named by a provider `api_key_env`, minus the resolved endpoint's effective key variable (`api_key_env` or `SERVO_API_KEY_ENV`), and minus `bash.env_strip`. A variable withheld once stays withheld: a `/reload` onto a config that names another one, and any child spawned afterwards, still keep the old name out, because the process environment still holds it. Plus `SESSION` (the session's directory), `SERVO_SESSION_ID`, `SERVO_SOCKET`, `SERVO_TOKEN`, `SERVO_BASH=1`, `PAGER=cat`, `GIT_PAGER=cat`, and `TERM=dumb`. The session `bin/` directory is prepended to `PATH`. `SESSION` and `SERVO_BASH=1` are set after the strip, so a result that names a file through `SESSION` cannot point at a variable the command is not given and configuration cannot remove the marker the CLI reads. `SERVO_BASH=1` marks the command as one the agent spawned, so the CLI hides and refuses interfaces meant for a person and sensitive commands such as `servo secret` and `servo plugin enable|disable`; it is an implicit guardrail, not containment, because a command can unset it before running `servo`. Tool output, live `tool.output` and `shell.output` streams, spilled output files, user input, model requests, prompts before storage/hashing, replies before persistence/display, tool metadata/errors, and child spawn specs pass the host redaction boundary using the contributed `Redactor` and `SecretStore`, in addition to the `secrets` plugin's hooks. While that boundary is active, streamed reply text and reasoning are released incrementally through the redactor's safe-prefix boundary so a secret split across chunks cannot be shown; live command output is redacted with the same hold-back, tool-call id and name metadata is streamed as it arrives and a description written ahead of the command follows as soon as it is whole, while the rest of the arguments is buffered until the attempt ends and emitted redacted (a call lets go of the words held before it, so it does not wait for them), and recorded tool arguments and command invocations are redacted without changing what a command runs. The store and redactor are both contributions of that plugin, so disabling it leaves the boundary inert, except in a session that already had the redactor, which keeps it across a `/reload`. |
| Several calls in one reply | Run sequentially in the order given. If one fails, the rest still run. |
| Result format | First line `exit=<code>[ signal=<sig>][ timeout] <duration>`, then the output. A named shell adds `shell=<name>[ (<notes>)] cwd=<path>` to that line, where the notes say `new`, `replaced <name>`, or `state not saved: <why>`. |

These rows are two jobs, deliberately. The shell manager owns everything about a
single call — spawn, the clamp, the process-group kill, the drain, decoding,
truncation, the header — so no executor can change how a command looks to the model.
The session supplies what a call inherits: `SESSION`, `SERVO_SESSION_ID`,
`SERVO_SOCKET`, `SERVO_TOKEN`, `SERVO_BASH=1` (not for a command a person runs), the
`bin/` entry on `PATH`, and the `outputs/` directory the truncation marker points at. The session also
holds what each named shell left, and its `shell=` and `cwd=` result fields.

## Commands and progressive disclosure

A command is the unit of model-facing capability. Plugins register `CommandSpec { name, summary, help, env_allowlist, subcommands }`:

- **summary**: one line in the prompt index, ≤60 words (soft cap, warned). It says *when* to use the command, in the style of a skill description.
- **help**: full usage text. The core answers `<name> --help` and `<name> -h` from it with no plugin code involved.
- **subcommands**: the help text of each subcommand. The core answers `<name> <subcommand> --help` and `-h` from it.
- **env_allowlist**: the caller's environment variables the command may see beyond the `SERVO_*` set. Empty by default.

How a spec is registered decides what runs:

- **Hosted** (`Registry::command`, with the spec the `Command` returns): the command is implemented in-process. The core creates `<session>/bin/<name>` as a symlink to the running `servo` executable. When invoked with `SERVO_SOCKET` set and `argv[0]` resolving to the executable in the session's `bin/`, the binary sees `argv[0] = <name>` and runs in **shim-client mode**: blocking std I/O and no tokio. It connects to `SERVO_SOCKET`, sends `command.invoke`, streams output, and exits with the returned code. A renamed or symlinked install elsewhere runs the normal CLI instead. Wire format: [protocols.md](protocols.md#dispatcher-protocol).
- **External** (`Registry::external_command(spec, program)`): an existing executable at an absolute path, symlinked into `bin/` as-is. The plugin contributes only the index line and help. For example, a plugin can make `gh` discoverable with curated guidance.

Rules:
- **Duplicate names** across plugins are a startup error that names both plugins.
- A command name that shadows a program on the user's `PATH` logs a warning at startup. The plugin command wins inside sessions.
- `servo` and `bash` are reserved: a shim must not replace the harness binary or the shell every call uses.
- Names match `^[a-z][a-z0-9-]{1,31}$`.
- Index order is plugin priority, then name. The index is rendered into the system prompt after a sentence that introduces it, as `- <name>: <summary>`.

A model sometimes calls a command as if it were a tool, as `fetch` with a `url`. Nothing runs, and the result says that it is a command and how to run it through `bash`. It is not run on the model's behalf: the arguments are ones the model made up, and the conversation would keep an example of a second tool ([ADR-0001](../adr/0001-single-bash-tool-progressive-disclosure.md)). Any other unknown name is answered with the name of the one tool there is.

The `mcp` plugin adapts MCP servers: one command per server with tools as subcommands, so the index grows per server, not per tool ([MCP client](mcp.md)). `@tool` functions are a planned adapter. See [plugin-system.md](plugin-system.md#adapters).

## System prompt

Built by the prompt builder from ordered **prompt contributions**, each tagged `<plugin>.<id>` for the budget breakdown. The rendered result for a session with commands is the draft below. Its three sentences on how to work are the only rules in it.

```text
You are servo, a helpful coding agent.

Keep going until the task is done, and check your work by running it. Do what was asked and no more. In your last message, say what changed and name anything you could not finish or check.

$SESSION/scratch is a folder for notes and files that don't belong in the project. It is kept with the session. $TMPDIR is emptied when the session ends.

The commands below are installed on PATH for this session. Run them with the `bash` tool,
and run `<name> --help` before first use.

{command_index}

Environment:
- os: {os} ({arch})
- cwd: {workspace_root}

Prefer plain language (ISO 24495-1:2023) in GFM markdown, with mermaid diagrams where they help. Mermaid is rendered automatically.
```

Four blocks make it up, and the split is what lets a plugin place its own:

- `core.base` — the opening and how to work. Order 0.
- `core.index` — the command section, its introduction included. Order 100, so a plugin block at a lower order renders between the base prompt and the index and one at a higher order renders just before the closing line. The index sorts at `i32::MAX` priority within its order, so a block that asks for 100 still renders above it.
- `core.environment` — the `Environment:` list, which the builder writes after every contribution, what an agent is told about itself included. All before it is the same in every checkout of the project, so a new session or agent in another worktree finds it in the provider's cache ([ADR-0155](../adr/0155-the-prompt-names-the-folder-last.md)). A base that an agent's definition brings replaces this block too.
- The closing line is written by the builder after that and counted toward `core.base`, so the per-contribution byte counts add up to the prompt's size exactly. Each contribution's token count is its own `bytes / 4`, which is an estimate per block rather than a share of the total, so the counts do not sum to `total_tokens`.

- The introduction of the command list says that they run with the `bash` tool, because a model that is only told they are installed can take them for tools of their own. An open session keeps the words it has, since the [comparison](#a-prompt-that-changes) looks at the commands and not at the words around them.
- The base prompt says nothing about how `bash` works. The tool description carries that, so it is written once, next to the schema it applies to. A one-line introduction and three sentences on how to work are a deliberate bet: how the model behaves is a benchmark question, not a wording question, and these are the cheapest things to tune later.
- Environment fields are one per line so a reader — the model included — can diff them, and so a long checkout path costs one line rather than wrapping the whole block. The architecture sits beside the operating system on one line, as `macos (aarch64)`. The `cwd` value is bounded to 120 bytes with a leading ellipsis, keeping the tail, so a long but valid checkout path costs little. It is not held to the budget of the base.
- The prompt names nothing that changes by itself and nothing the model can ask for: no date, which `date` prints, and no shell, which the tool's name already says. A session resumed on a later day renders the same bytes, so it keeps the provider's prompt cache ([ADR-0076](../adr/0076-the-prompt-states-nothing-that-changes-by-itself.md)). What does change it is [told in a message](#a-prompt-that-changes).
- The closing line, whose wording the owner approved, asks for plain language as ISO 24495-1:2023 describes it, and says that the terminal draws `mermaid` diagrams. The user's own `session.output_instructions` takes its place in every prompt, an agent's too, and an empty one leaves it out (`S984`). That text counts as `core.output_instructions`, so it is not held to the budget of the base. It asks for no form of summary, which gave paragraphs where a table or a list says more.
- The tool description, not the prompt, says what a named shell keeps.
- The index section is omitted entirely when no command is visible to the model, its introduction included. An owner-capable session lists the core `ask-user` command; a headless or child session has no owner and omits it. A command's `Command::requires_owner` filters commands from the prompt index, `PATH` shims, and dispatcher catalog together.
- `inspect --system-prompt --json` reports those contributions by tag, and lists the same command index as `commands[]`, which is what a test reads to check that a plugin's command reached the model.

The plugin-system spec owns the ordering rule, the duplicate-name and reserved-name errors, the builtin-name warning, and the contribution trait.
- Budget:
  - Base contribution: ≤150 tokens, raised from 125 for the closing line. The CLI reports it through `servo session inspect --system-prompt --json`, and the [offline tests](quality.md#performance-targets) hold it to that.
  - Base plus index plus contributions: the warning-only budget `budgets.system_prompt_warn_limit` (default 10000). Exceeding it warns at startup and in `servo session inspect --system-prompt`, listing the top contributors, without trimming context.
- `servo session inspect --system-prompt` prints the exact rendered prompt and tool schema, with per-contribution size estimates. In the TUI, `/inspect` shows the running session's own prompt, each contribution under its name, with its messages and the records behind them.

### A prompt that changes

A session goes on with the prompt it has when a `/reload`, a change in `/config` or `/plugin`, or a resume renders another one, also in another folder
([ADR-0142](../adr/0142-a-session-keeps-its-prompt-and-is-told-what-changed.md), [ADR-0154](../adr/0154-a-session-keeps-its-prompt-in-another-folder.md)). A new prompt would lose the provider's cache of the whole
conversation, and [Claude's earlier thinking](provider-apis.md#on-messages-nothing-before-it-may-change) with it.

- **The difference is one message.** Before each request the session compares what the model knows with what a prompt rendered now would say. If they
  differ, it commits a `developer.message` with `quiet` and `prompt_changes`, ahead of the message that opens the turn. A plugin's
  [entries](plugin-system.md) are listed as new, changed, or gone. A context file or a rule that always applies is sent whole, and so is a
  block without entries or one that was not there. A session that was moved, or forked into a worktree, is told its folder first.
- **What the model knows** is the parts of the prompt in force, from the newest `system_prompt_layout` in the log, and then the `prompt_changes` of each
  message after it that no context edit took out. Two changes that cancel out before the next message are not mentioned.
- **The words around the entries are not compared**, and `core.base` is not either, the closing line included, except for the folder it names, which the layout has as `cwd`. A session keeps those it began with. The user's own `session.output_instructions` are compared.
- **The prompt is written anew** when nothing before the conversation or in it can be kept: the first reply that the last request carried was summarized or
  dropped, as a compaction does; the cache markers were turned on or off; the definition of `bash` changed; or, on a resume, the encoder version is
  another, `job` came or went (which changes `bash`), or the log holds no layout or no text of the prompt. While a session runs this is a `prompt.renewed`, and on a resume it is
  part of `session.resumed`. Messages with `prompt_changes` that the model still reads are dropped with it.
- **A session that has asked nothing yet** takes the new prompt at once. So does one whose prompt somebody else rendered, as an agent started with a copy of its parent's conversation has.
- **A `/btw` copy asks with the prompt in force** and tells its model nothing new.
- **A cache that is lost all the same is a warning** (`prompt_cache`), unless the caching mode is `none`. It names the cause: the cache markers, the encoder, `job`, or a log that lacks the prompt or its layout.
- Nothing else is shown to the person. [`/inspect`](surfaces.md) has the message as `Servo told the agent what changed`, and `servo session export` leaves it out.

#### A command that comes and goes

`Command::available` says whether a command can be used now, for one that depends on something outside the session, as `browser`
does on the Mac app ([ADR-0161](../adr/0161-a-command-can-come-to-a-running-session.md)). The session asks before each request,
after the owner's message is in the conversation. A command that came is put on the `PATH` and hosted, and the
message about what changed names it. One that is gone is named too. It stays hosted until a reload, so that it can say itself
why it does not work. Nothing else is read again, and an agent does with the commands it was started with.
