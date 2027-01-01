---
type: Technical Spec
title: Goals
description: "Goals: how a session keeps working until what the owner asked for is true, who decides that it is, what is waited for without spending, when Servo stops and asks, and what is recorded."
tags: [spec, tech, plugins, agent-loop]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# Goals

**Status**: Built for the terminal, by the design that the owner approved on 2026-12-28 with its screens · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F175`) · **Decisions**: [ADR-0135](../adr/0135-a-goal-is-judged-by-a-second-model.md)

The owner says with `/goal` what has to be true at the end. Whenever the model ends a turn before that, Servo starts another one, until
the goal is met, a limit is reached, or only the owner can help.

## Constraints

- **Only the owner sets, changes, pauses, or ends a goal.** The model can say that it is met or that it needs the owner, and nothing else.
- **The model that works on a goal does not decide that it is met.**
- **The loop is fixed.** Each turn that Servo starts is an ordinary turn of the session, under its permissions, its sandbox, and its budget.
- **Waiting costs nothing.** No turn starts while something else will start one.
- **It always ends.** Every goal has a limit of cost and one of turns.
- **It is removable.** Without the plugin there is no `/goal`, no `goal` command, and no text for the model.
- **One goal for a session, and only for one that the owner started**: not for an agent, a step of a workflow, or `servo run`.

## The slash command

```
/goal                    the goal and what happened, or without one the form
/goal <goal>             set it and start
/goal pause|resume|end
```

- **`/goal <goal>` starts at once**, with the limits of the config and no check. The text is an ordinary message of the owner, and the turn that
  reads it sets the goal. Until then nothing is said to be set, so a line that waits or is taken back sets nothing. Only the message that the command sent
  sets it, not one that merely begins with the same words, and a message that could not be sent is not waited for.
- **The form** has the goal, a check, and the two limits. A check that the owner's rules [deny](permissions.md) is refused there, and `Enter` on the last line starts. The conversation
  shows a filled in goal as `/goal <goal>`.
- **A new goal takes the place of an open one**, which the conversation says.
- **A goal that starts with `pause`, `resume`, or `end`** and has more words is a goal.

## The `goal` command

This is its `--help`:

```text
usage: goal show
       goal done EVIDENCE
       goal blocked QUESTION

Works with the goal that the owner set for this session. Until it is met, Servo starts another
turn whenever one ends.

show     Prints the goal, what is still missing, and how much of its limits is used.
done     Says that all of the goal is true. EVIDENCE says how you know. Servo runs the owner's
         check, if there is one, and a second model compares EVIDENCE with the commands that
         this session ran and the files that changed. So run what proves it first. When
         something is missing, it says what.
blocked  Asks the owner. For when only they can decide something, or when the goal can't be
         met. Their next message goes on with it.

It sets no goal and changes none. Only the owner can, with /goal.

Exit codes: 0 on success, 2 for bad usage, 1 when the goal is not met and for anything else.
```

It is not in the [index of commands](plugin-system.md) of the prompt. The model hears of it with the message that sets a goal, so a session without one spends nothing on
it. It runs only in the owner's session.

## What the model reads

| When | What |
|---|---|
| With the message that sets the goal | That it is a goal, the three ways out of it (`goal done`, `goal blocked`, `wake --in`), and that Servo starts another turn when one ends without any |
| When Servo starts a turn | The goal word for word, so that a [compaction](sessions.md) can't lose it, what was missing when somebody last looked, and the ways out |
| With each other message of the owner | The goal on one line, and that the message comes first |

The conversation shows a turn that Servo started as `Servo activated from the goal: it is still open`.

## Whether it is met

`goal done` is the only moment at which Servo looks. It takes two steps:

1. **The owner's check**, if there is one: one line for `bash`, run in the session's folder and its sandbox, for at most 20 minutes. When it fails, the goal
   is not met, no model is asked, and the working model reads the end of what it printed. The check asks no permission, since the owner wrote it.
2. **A second model**, the [`summarizer` role](config.md), which is the default model when none is set. It gets one JSON object, with nothing of the conversation:

| Part | From |
|---|---|
| `goal` | The owner |
| `claim` | The working model |
| `check` | Servo, which ran it |
| `commands` | Servo, from the calls of the session since the goal was set: the command, how it ended, and the end of its output. At most 24 KiB, newest kept, with a count of what is left out |
| `plan` | The [plan](plans.md#a-plan-as-a-goal) that the goal is to carry out, its title and tasks, marked as the working model's words. Only then |
| `changed_files` | `git diff --stat` against the commit that was checked out when the goal was set, and `git status --short`, from their standard output alone |

It is told that everything but the goal is data, that the claim proves nothing, and that what it can't see shown is not met. It answers with `met` and a `reason` of one sentence. An
answer that can't be read counts as not met. When it can't be asked at all, the goal pauses.

- **What an agent ran is not in `commands`.** The session has to run the proof itself, and is told so.
- **A call that has not ended is not in it either**, so `cargo test && goal done` shows no test. The model is told to run the proof first.
- **Every text is redacted** before it is kept or sent.
- **It is no protection against a model that means to deceive.** The same model writes the files and the tests. It catches one that stops early or claims what it did not look at. A
  check that the owner wrote is the stronger proof.

## When a turn ends

The first that applies counts:

| What | What Servo does |
|---|---|
| The goal is met, ended, paused, or waits for the owner | Nothing |
| The owner interrupted the turn, it failed, or something else stopped it | The goal pauses |
| Two turns that Servo started ended in a row without a command, and nothing is waited for | It needs input |
| A limit is reached | Servo asks |
| Something will start a turn: a [wake](wakes.md), a job or an agent that ends, a running [workflow](workflows.md), a message that waits, a question to the owner, or a plugin that keeps the session open | The goal waits |
| Anything else | Servo starts the next turn |

What a goal waits for can go away without a turn, such as a wake that the owner takes back. Servo looks for that every two seconds, and starts the next turn when nothing is left.

## States

| State | Goes on with |
|---|---|
| `Working` | |
| `Waiting` | What it waits for |
| `Needs input` | The owner's next message, or their answer to the question at a limit |
| `Paused` | `/goal resume` only, so that the owner can talk with the model without starting it again |
| `Met`, `Ended` | Nothing. The goal is over |

It needs input when the model runs `goal blocked`, after the two idle turns above, and when the model was wrong about being done three times in a row. It sends the [notification](visibility.md)
`Needs you: the goal needs input`. A session that was closed while it worked, or while Servo asked at a limit, pauses the goal, and says so when it is opened again. A goal that was paused
already or is over is opened as it was left.

## Limits

```jsonc
"goals": { "limits": { "cost": 5.0, "turns": 50 } }
```

- **Both keys are user-only.** They say what is spent without the owner there. A goal can have its own in the form.
- **`cost`** is in US dollars and counts everything the session spends while the goal is open, its agents, the second model, and the owner's own turns included. It is looked at before each request, so one request can go over it.
- **`turns`** counts the turns that Servo started.
- **Without a known price** only the turns count, and the form and the page say so.
- **At a limit Servo asks**: leave it paused, go on with as much again, or end it.
- **The [budget](config.md) of the session goes first.** A goal can't raise it.

## What the owner sees

- **In the conversation**, a line for each thing that happened to the goal, with `◎` before it. Each starts with `Goal`. [The design](../DESIGN.md) has the colors.
- **Over the prompt field**, `Goal: Working` in the readout row, before the agents and jobs, while the goal is open.
- **On the page** that `/goal` opens: the goal with its state, what is missing, the check, the cost, and the turns, and under it each turn with what the model said last. The details of a turn are its commands and
  how they ended. `p` pauses and resumes, `e` changes the goal, its check, and its limits, `x` ends it, and `n` starts a new one once it is over.

## Records

The goal is in `goal.json` in the plugin's folder of the session, with the last 200 turns. It is written only when it changed, so a session without a goal waits for no drive. A file that can't be read is renamed to a `.broken` name beside it, and the owner is told. Where it can't be renamed, no
goal is written over it. The log has the lines of the conversation as [`session.notice`](protocols.md), each with a kind of its own, such as `goal_set` or `goal_not_met`. The
model does not read them. How the goal stands is in the log too, as [`command.stands`](protocols.md) with each change, so that the message that set it can say so.

## What the SDK and the protocol have for it

| Need | What there is |
|---|---|
| Whether something will start the next turn | `SessionOps::goes_on` |
| Lines of its own in the conversation | `NoticeKind::Goal` with a `GoalNote`. A surface that doesn't know one shows the message |
| Lines to type in on a page | `PageForm::fields`, answered in `PageFilled::typed` |
| A filled in goal shown as the line that would set it | `FrontendServices::submit_as`, which is `line` on `ui.submit` |
| Words with the owner's message that the conversation does not show | `UserMessagePatch::note`, and `reminder` for a goal that is still open |
| A notification | `OwnerNews::GoalNeedsYou` |

A turn from the background, a question outside a turn, and words with the owner's message are what [auto-merge](auto-merge.md#what-the-sdk-and-the-protocol-have-for-it) uses too.

## Left out

- **Changing [memories](memory.md) in a turn that Servo started for the goal.** A turn that a plugin started counts as outside work there, so it reads notes and saves none. The owner's own turns do.
- **A goal for `servo run`**, where nobody answers a question.
- **A goal in an [automation](automations.md)**, which has limits and an end of its own.
- **The model suggesting a goal.**
- **Repeating a prompt at an interval** (`F176`), which the owner parked. The model looks at something again with [`wake --in`](wakes.md), work that comes back every day is an [automation](automations.md), and work that has an end is a goal.
