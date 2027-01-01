---
type: Technical Spec
title: Wakes
description: "The wake command: how the model waits for background commands and agents or for a time, which jobs a wake covers, waking on output, and how a job's end is told once."
tags: [spec, tech, jobs, agents]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# Wakes

**Status**: Delivered · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F187`, `F206`) · **Decisions**: [ADR-0111](../adr/0111-waiting-is-a-command-of-its-own.md)

A wake starts a new turn when something the session waits for has happened. The model arms one and ends its turn, in place of
sleeping or polling.

## The `wake` command

This is its `--help`:

```text
usage: wake [all | any | <id>...] [--only agents|commands] [--within TIME]
       wake <id> --on-output TEXT [--within TIME]
       wake --in TIME

Have this session woken when background jobs or agents end, or after a time. Prefer it
over `sleep` whenever you have to wait.

wake does not block. Once it prints `wake armed`, you can safely end your turn: a new
turn starts when the wake fires. A wake stays armed until it fires, also when other
turns run first, so there is no need to arm it again or to poll.

What to wait for:
  all            every job and agent now running; the default
  any            the first of them to end
  <id>...        these ones, once all of them have ended
  <session id>   once that session has finished, from `session ls`; its last reply
                 comes with the wake. It doesn't fire while that session waits for the
                 user. Two sessions can't wait for each other.

`all` and `any` skip jobs started with `job start --exclude`. An id never does. Jobs
started after the wake was armed are not part of it.

Options:
  --only agents|commands   narrow all or any to one kind; not with an id
  --within TIME            also wake after TIME, such as 90s, 20m, or 1h, if the wake
                           has not fired by then; nothing is stopped
  --on-output TEXT         wake when a line of the job's log contains TEXT, or when the
                           job ends first; takes the id of one command
  --in TIME                wake after TIME, from 1m to 24h, with nothing to wait for; to
                           look again at something outside this computer

Each look after `--in` costs a turn. When a command can do the waiting, such as one that
polls until a deploy is done, start it with `job start --wake` instead. A session has one
`--in` wake at a time: a new one takes the place of the one before.

TEXT is matched exactly and is case-sensitive. A line that is already in the log
counts: it is printed, and no wake is armed.

A job that has already ended has its status printed, and no wake is armed for it. Each
ended job wakes you once, however many wakes cover it. A job you stop with `job kill`
does not wake you.

An agent's answer reaches you without a wake. Waiting on agents decides when: with
`all` or ids their answers arrive together, and with `any` each one starts a turn of
its own. A turn that is still running reads every answer that is there.

When woken by a command, read its output with `job logs <id>`.

Exit codes: 0 when a wake is armed or there is nothing to wait for, 2 for bad usage,
1 for an unknown id or any other failure.
```

What it prints:

| Case | Output |
|---|---|
| Armed | `wake armed for 2, agent 3` |
| Armed for a session | `wake armed for session 01K3TA`, on a line of its own beside jobs |
| A session that has nothing to do | `session 01K3TA has finished already; no wake armed`, `was stopped already`, `ended with an error already`, or `is saved, not open, so it does nothing` |
| Armed for a time | `wake armed in 10m`, or `wake armed in 10m, in place of the one for 5m` |
| A job that has ended | `1 already ended (exited 0); no wake armed`. When others are armed, it has a line of its own below theirs |
| Nothing runs | `no background jobs are running`, or `no agents are running` and `no background commands are running` with `--only` |
| Only excluded jobs run | `nothing to wait for: job 3 (dev-server) is excluded; wake 3 waits for it`, or `jobs 3, 5 are excluded; wake 3 5 waits for them` |
| The text is in the log already | The first line that has it, cut to 500 characters |
| The log is past its size cap | `wake armed for 3`, and on stderr that later output is not kept, so only the job's end can fire it |

- **Core registers it**, so it works without the `jobs` or the `agents` plugin.
- **It goes with `job` and `agent`.** A session that is given either one has it, whatever the `commands` of its
  [definition](subagents.md) or an older record of what it was given says, and a session with neither does not. It writes nothing, so a
  read-only session has it too. The prompt, `PATH`, and `servo session inspect` follow the same rule.
- **`job wake` and `agent wake` are refused** with exit `2`, and the message has the line to run in their place, such as
  `wake 2`. The conversation of a resumed session still has the old form.
- **When one ID is unknown or unverified, nothing is armed**, for the others either. `all` and `any` skip an unverified job and
  say so, and are refused when nothing else runs. An agent of an agent, such as `3.1`, is refused, because it answers the agent
  that started it.
- **Refused with exit `2`:** `all` or `any` beside an ID, `--only` beside an ID, an empty TEXT, and `--on-output` with several IDs,
  with an agent, or without an ID, a time for `--in` below `1m` or above `24h`, and anything else beside `--in`. An ID given twice counts once.
- **It touches only the session**, so it runs without a question in the permission mode `manual`.

## Which jobs a wake covers

- **A wake covers what runs when it is armed.**
- **`job start --exclude`** keeps a job out of `all` and `any`. It is for one that runs until it is stopped, such as a development
  server, which would hold `wake all` forever and answer `any` with a crash. The job is like any other in every other way: it stops
  with the session, and it keeps a [detached session](detached-sessions.md#what-counts-as-running) from being empty.
- **An excluded job that ends by itself is told with the next wake that brings a message.** It starts no turn, so it can stay
  untold when no such wake comes. `job list` shows it in any case.
- **`job start --wake`** arms the wake in the same step that lists the job, before anything watches the process end. So a job that ends
  at once still starts a turn. It prints only the ID, as without it. When the start fails, nothing is armed and nothing is told. With
  `--exclude` it is refused, with exit `2`.

## When it fires

- **The end of a job is told once.** Each job has one mark, that its end was told. A wake that fires sets it, and so does a command that
  prints how the job ended: `wake <id>`, and `job kill` on one that had ended. `job list` does not. A wake leaves out jobs with the mark.
  One with nothing left to tell is dropped, and starts no turn.
- **`job kill` from the model sets the mark** before it signals the job, so no wake tells of it. An `any` wake goes on waiting for the
  others. A kill that fails while the job still runs clears the mark.
- **Only a `bash` call of the model counts as the model.** A job that the owner stops, with `/jobs`, `!`, or the key that stops
  every job, is told, and so is one that a background job stops. Core goes by the origin of the call, since an owner's `!` has a call ID too.
- **`--within`** takes a whole number with `s`, `m`, or `h`, at least `1s`, as
  [`--max-time`](starting-sessions.md#--max-time) does. When the time is up a turn always starts, also when only agents are waited for. It
  names what still runs and what has ended, and reads the answers that are there. The wake is then used up, and other wakes stand. When
  the wake has fired before, the time is forgotten. The time that the computer sleeps does not count.
- **`--on-output`** compares TEXT with each line of the job's log after its terminal escapes are removed and it is redacted again,
  as `job logs` shows it. So it cannot be used to guess a secret. One reader goes through the file from its start and then
  waits for more, up to where core says that finished lines have reached the file, so no line falls between reading and
  watching. A line that redaction holds back is seen when it is let go, at the latest when the job ends, and so is a last line with
  no newline.
- **`--in`** waits for a time and for nothing else. It is for something outside the computer that no command can wait for, so it
  works with no job at all, and fires whatever jobs do. A session has one at a time, and a new one takes the place of the one
  before. Like any wake it keeps a [detached session](detached-sessions.md#what-counts-as-running) and a headless run from ending.
- **50 of those in a row are the most.** Each look is a turn, and nothing else would end a session that keeps looking. After 50 with
  no message from the owner in between, `wake --in` is refused with exit `1` and the owner gets a warning. Their next message
  starts the count anew.
- **A wake waits behind a turn that runs.** So a job that ends during a turn starts another one after it, also when the model has read its
  log by then.

**Agents** are different, because [their answers](subagents.md#results) start turns by themselves. A wake on agents alone sends no
message of its own, except when `--within` is up. It holds their answers back until the last of its agents has ended. On agents and
commands together it is the same: the answers wait for the last *agent* and never for a command, which may not end, and the
commands are told when the whole wake fires. The last call that names agents decides which are held, and `any` holds none. An `any` wake passes over
an agent that ends without an answer to deliver, and goes on waiting for the rest. An agent that the
owner stops starts no turn, because the owner is at the session, unless an answer of another one was waiting for it.

### What ends a wake early

| Session | A wake is lost when |
|---|---|
| Any | Its process ends or crashes. A wake is not in the log, and its jobs stop with the session |
| A terminal's, attached or not | Nothing else. A turn that fails or is interrupted leaves it armed |
| `servo run`, and an agent | A turn fails, is interrupted, or is stopped by a limit, because that ends the run or the agent |
| A run with `--max-time` | The time is up |

## What the model reads

A wake is a developer message. It has only facts that Servo knows, and never a line of a job's output, which would arrive with too
much authority. A model chose a job's name, so it is cut as an [agent's label](subagents.md#results) is. Agents whose answers the
same turn reads are not listed. The line about `job logs` is left out when no command is named.

```text
Background jobs you asked to wake on ended:
- 2 (wait-pr-254): exited 0 after 7m
Excluded jobs that ended too:
- 3 (dev-server): exited 1 after 12m
Use job logs <id> for the output, then continue.
```

```text
1h is up. Still running:
- 2 (wait-pr-254): running for 1h
Ended:
- 1 (build): exited 0 after 5m
Nothing was stopped. This wake is used up: run wake again to keep waiting.
Use job logs <id> for the output, then continue.
```

```text
Background job 3 (dev-server) printed the text you waited for. It is still running.
Use job logs 3 for the output, then continue.
```

```text
10m is up, which you asked to wait.
This wake is used up: run wake again to keep waiting, or continue with what you waited for.
```

The lines of the three commands in the prompt's [command index](agent-loop.md):

| Command | Line |
|---|---|
| `wake` | Wait for jobs or agents without `sleep` or polling: it returns at once, you can safely end your turn, and a new turn starts when they end. |
| `job` | Run a command in the background, such as a server or a long build (use this, not `nohup` or `&`), and list, read the log of, or kill background jobs. |
| `agent` | Use to delegate work. Give a self-contained task to another session with `agent start`. It works in its own context and reports its answer back here by itself. |

## Changes to `job` and `agent`

```text
job start [--name NAME] [--wake | --exclude] -- <command...>
```

- **`job list`** ends the row of an excluded job with `excluded`, and that of one that a wake covers with `wake armed`.
- **`job kill`** names the job: `1: killed`.
- **`job --help`** loses `wake`, and says this about waiting:

  ```text
  Options of start:
    --name NAME    a label for `job list`
    --wake         also arm a wake for this job, as `wake <id>` does; you can then safely
                   end your turn
    --exclude      leave this job out of `wake all` and `wake any`; for one that runs until
                   it is stopped, such as a development server

  Without --wake, a job that ends does not wake you. Use `wake` to wait for jobs that are
  already running, and prefer it over `sleep`. To wait until a server is ready, use
  `wake <id> --on-output TEXT`. If an excluded job ends by itself, the next wake says so.
  ```

- **`agent --help`** loses `wake`, and says this in place of how to use it:

  ```text
  To wait for agents, you can safely end your turn: each answer starts a new one. To have
  several answers arrive together, run `wake` first, with their ids or with
  `--only agents`. Never wait with `sleep`.
  ```

## In `/jobs`

A wake for a time has a row of its own among the running jobs, since the owner may want to know why a quiet session is about to go
on: `Timed wake` with the time that is left. `x` there takes the wake back without a question, because nothing is lost with it,
and so does `/jobs kill wake`. `/jobs list` says `Timed wake in 10m`. While one is armed, `Wake: 10m` stands
[above the prompt field](title-and-status-rows.md) beside the number of jobs.

## What surfaces and plugins see

| Addition | Purpose |
|---|---|
| `BackgroundStart::label`, `::excluded`, `::wake` | Core knows a command's name, that `all` and `any` skip it, and that a wake is armed as it starts |
| `BackgroundEntry::excluded`, `::wake_armed` | For `job list` |
| `BackgroundWake::Jobs(Vec<String>)` | Several IDs |
| `WakeRequest { on: BackgroundWake, within: Option<Duration>, output: Option<String> }`, `BackgroundProcesses::arm(&WakeRequest)` | One call for every kind of wake, which returns what it selected as `wake_entries` does. The default refuses `within`, `output`, and several IDs |
| `BackgroundWakeEvent::why`, `::still_running`, `::also_ended`, and the jobs' names | A headless run gets only the event and hands it back, so the message and the trigger are made from it |
| `BackgroundProcesses::kill_for(&BackgroundKill)`, with the job's ID and the call that asked | Core looks up whose call it is. The default is `kill`, which is nobody's |

| `BackgroundWake::Timer`, `WakeRequest::after(Duration)`, `WakeReason::Timer` | A wake for a time alone |
| `BackgroundProcesses::timer()`, `::stop_timer()` | What the wake for a time still waits, and a way to take it back |

Each is additive. The existing `wake` methods stay.

[`WakeTrigger`](protocols.md) gets these kinds, which an older build reads as unknown ones:

| Kind | When | Terminal note |
|---|---|---|
| `{kind:"wake_time", count}` | `--within` was up with `count` jobs still running | `Servo continued with N background job(s) still running` |
| `{kind:"job_output", job}` | `--on-output` matched | `Servo continued after background job N printed what it waited for` |
| `{kind:"session", id, title?, how}` | A [session that was waited for](session-messages.md#waiting-for-a-session) is done, or the time of `--within` was up | `Servo continued after Rate limiter finished`, `was stopped`, or `failed`, or `Servo continued with Rate limiter still at work` |
| `{kind:"timer", seconds}` | The time of `--in` was up | `Servo continued after waiting 10m` |

## Testing

| Area | Cases |
|---|---|
| Told once | One job under two wakes of the same words; under `wake 2` and `wake all`; under two `any`; after `wake 2` printed its end |
| Stopping | The model kills the only job of a wake, one of two, and one of `any`; a kill that fails, also when the other job ends meanwhile; the owner stops one with `/jobs`, with `!`, and all at once; a background job stops one; a job ends as it is killed |
| Choosing | Several IDs with one that ended and one unknown; `all` and `any` with an excluded job, and with nothing else; an excluded job by its ID, and one that crashed before the next wake |
| Who has it | A definition with `commands: [job]`; an agent that was started before `wake` existed; a read-only session; neither `job` nor `agent` |
| Starting | `job start --wake` on a command that ends at once, and on one that cannot start; `--wake` with `--exclude` |
| Time | Up before and after the end; with one of two ended; on agents with and without an answer; with `--on-output` |
| A time alone | With no job; the shortest and the longest; a second one in place of the first; taken back by the owner; the end of the session; the 51st, and after a message; an excluded job that ended meanwhile |
| Output | A line in the log already, one that is written as the wake is armed, one in two pieces, with colors, held back by redaction, without a newline, past the cap, and with a secret in it; the job ends first |
| Agents and commands | Two answers and a command that never ends; without either plugin; an agent that ends its turn with a wake armed; the owner stops the last agent of a wake |
| Old forms | `job wake 2` and `agent wake any` name the new line and exit `2` |
| Sessions | A headless run and a detached session stay until the wake has fired |
