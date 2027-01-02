---
type: Technical Spec
title: Auto permissions
description: "The auto mode: which commands a reviewing model checks, what it sees, how a flagged command is refused and then asked about, the owner's policy, and decision models such as Jev."
tags: [spec, tech, permissions, security, providers]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Auto permissions

**Status**: Built, apart from what names a later feature (`F133`) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F124`, `F209`) · **Decisions**: [ADR-0054](../adr/0054-command-permissions.md), [ADR-0064](../adr/0064-auto-refuses-first.md), [ADR-0143](../adr/0143-auto-is-the-default-mode.md)

In `auto`, a model reviews each command that no rule decides, so the owner hears only about
the risky ones. This spec adds to [Permissions](permissions.md), whose rules, answers, and
questions stay as they are.

The owner approved the config keys, events, and SDK names below on 2026-12-25.

## Configuration

`auto` is the mode where nobody set one, so nothing has to be configured. Everything is optional:

```jsonc
{
  "model": {
    "default": "anthropic/claude-opus-5-6",
    "decision": "anthropic/claude-haiku-5-5",
    "permissions": "typesafe/jev-1.16.0"
  },
  "permissions": {
    "mode": "auto",
    "auto": {
      "context": "commands",
      "allow": ["Pushing to feature branches"],
      "flag": ["Anything that touches the staging database"]
    }
  },
  "providers": {
    "typesafe": {
      "preset": "typesafe",
      "api_key_env": "TYPESAFE_API_KEY",
      "models": { "jev-1.16.0": { "flag_above": 0.22 } }
    }
  }
}
```

| Key | Meaning | A project may |
|---|---|---|
| `model.permissions` | The model that reviews commands | Not set it |
| `permissions.auto.context` | What the reviewer sees: `minimal`, `commands` (default), or `scripts` | Not set it |
| `permissions.auto.allow` | What is fine, in plain words | Not set it |
| `permissions.auto.flag` | What to be careful about, in plain words | Add entries |
| `flag_above`, on a model | The score at which a decision model's answer counts as risky, above 0 and at most 0.5 | Not set it |

**A project cannot turn `auto` on.** The stricter mode a project may ask for
([permissions](permissions.md)) is `manual` only, over `all` or over `auto`. A project's `auto` is
refused with a hint that names `manual`. Otherwise a repository could spend the owner's money and
send their messages to another model.

`allow` and `flag` are advice that a model interprets. What must never run belongs in
`permissions.commands` as `deny`, which no reviewer can override. Each list holds at most 50
entries of 500 characters.

## The reviewing model

The first of these that is set is used: `model.permissions`, `model.decision`, then the small model
beside the owner's default model, then that default model itself.

**The small model** is one the provider's [preset](provider-setup.md#presets) names for a family of models, such as Claude Haiku for Claude.
The same provider and key serve it, so nobody new receives the commands. The default model and its backups stand behind it, and
any failure of the small model moves on to them, because Servo guessed that the owner's key can use it. A provider at an address of
the owner's own, and a model with no small one known, have the default model review.

**Only the owner's own values count.** A project may set `model.decision` and `model.default`
for other work, and those are ignored here, or a repository could pick its own reviewer. `-m`
and `SERVO_MODEL` are the owner's. Switching the session's model with `/model` does not change
the reviewer. If only a project names a model, `auto` is a config error that names
`model.permissions`. A project's `extra_body` for the reviewer's provider is left out of reviews.

**Agents and nested runs take the parent's reviewer**, with its cutoff, context level, and
policy. Otherwise `servo run -m some-weak-model` from a `bash` call would choose its own.

### Two kinds of model

`model.decision` and `model.permissions` each take either kind:

| | Ordinary model | Decision model |
|---|---|---|
| Examples | Claude Haiku, GPT, a local Qwen | Jev, and others that copy its request |
| Its `api` | Any of the five in [provider APIs](provider-apis.md) | `systemone` |
| Answers with | Yes or no for each question, and a sentence of why | A probability for each question |
| Becomes a yes | When it says so | At or above `flag_above` |

- **Core asks both the same way**: some content, and yes or no questions about it. Whatever
  else uses `model.decision` later gets both kinds without knowing which it has.
- **A decision model cannot hold a conversation**, so naming one as `model.default`,
  `model.summarizer`, or a backup of either is a config error, `/model` refuses one, and no list of models for a conversation
  shows one: not `/model`, setup, an app, or an editor. The list of reviewers does.
- **An ordinary model** gets no tools, its lowest effort level other than `none` unless the config
  sets one for it, and a structured answer where it supports one. Elsewhere it is told the format,
  and an answer that does not fit counts as a failed review.
- **A `backup` list** works as [elsewhere](provider-setup.md#backup-models), and may
  mix both kinds. `backup_switch: "ask"` does not apply, because a question about the reviewer would
  come before the question about the command. A reviewer that has a backup gets two tries, or one when it
  does not answer in time, so that the backup still fits in the 30 s. The one that answered is asked
  first from then on, until the reviewer is started again.

### Choosing the reviewer

`r` on Auto in `/permissions` lists the models that could review: Jev at each provider that serves it, other decision models that a
provider lists, the models the config names, and the one that reviews when none is named. Any other is behind "All models", which is
the list of `/model`. Each says its price, its cutoff, whether its key is there, and who receives the commands.

- **Who is new to them is said first.** When a company that gets no commands today would, the owner is told
  what it gets and asked, before a key or anything else. The working model's provider gets them already.
  A gateway is named with the maker behind it when only one can serve the model.
- **A provider without a key is added on the way.** The key is checked with the free model list, and the
  entry and `model.permissions` are written in one step. Closing the page before that writes nothing.
- **It applies from the next command**, without `/reload`. Choosing the one that reviews anyway unsets `model.permissions`.
- **From a script**, `servo provider add <preset> --reviewer` does the same and prints who receives the commands. It
  needs `--model`, except for `typesafe`, where the newest Jev is meant.

`ProviderAdmin::reviewers` is where a surface gets the list, so what is said of who receives what is decided in one place.

### `systemone`

This API is built into core. It sends `POST <base_url>/systemone`
with `model`, `state`, and `questions`, and reads one probability per question. Its answers
carry no reason.

- **The `typesafe` preset** uses `https://api.typesafe.ai/v1` and `TYPESAFE_API_KEY`. Its key is
  checked with the free model list. Guided setup leaves it out, since it cannot be a main model, and
  it is offered where [a reviewer is chosen](#choosing-the-reviewer).
- **OpenRouter, OpenCode, and OpenCode Go** serve Jev under keys the owner may already have, and their presets ask it over
  `systemone` by themselves. They go by the name: `jev-` and a version, `latest`, or `preview`, so `typesafe/jev-router`, an
  ordinary model, is not one. Vercel serves Jev on a
  path that has to be confirmed before it is built on.
- **A provider's own list** can mark a model with `"type": "decision"`, as OpenCode's does. Such a model is asked over `systemone`
  whatever its name is, also when the entry states another `api`. `api_by_model` wins over the mark, and names the decision
  models of a gateway that marks none.
- **Jev's price** ships with the presets, $0.042 per million input tokens and nothing for output, because the
  models.dev catalog does not list it. A configured `pricing` or a price in the catalog wins.
- **A local server** that speaks it works as a provider with `"api": "systemone"`.
- **A model is pinned to a version.** TypeSafe says that its `jev-latest` alias can change
  answers without notice, which would make the cutoff wrong. `servo doctor` warns when an alias
  is configured.

**The cutoff is an estimate.** Servo ships 0.22 for Jev and uses 0.2 for a decision
model it does not know, and `/permissions` marks both as not measured. In one published test on
Jev 1.13, a cutoff of 0.5 missed 38% of unsafe tool calls and 0.22 missed 0.4%. But 0.22 was
chosen on the same data, and for a different question than the ones below. After Servo's own
[measurement](#measuring-it) of Jev 1.16 it stays, by owner decision (2026-12-31).

## Which commands are reviewed

This row joins the [decision table](permissions.md#how-a-command-is-decided), after the
read-only list:

| Condition | Result |
|---|---|
| The mode is `auto`, and it is a plain project edit | Run |
| The mode is `auto` | Review |

- **A line is reviewed once, as a whole**, with the parts that need it marked. `cd x && make`
  is one review.
- **A line that a rule already refuses or asks about is not reviewed.** Its result cannot
  change.
- **A line that cannot be read is flagged without a review.** The model is told which
  word or option leaves open what the line runs, and to write that part out. The next one before the owner's next message is asked about.
- **MCP tools and Servo commands that act** are reviewed with their arguments. `agent start`
  and `agent send` are not: they change nothing themselves, and every command the agent runs is
  checked. They are for an agent that is [another program](program-agents.md), whose commands are not. On a line that
  sets a variable they are reviewed too, because `agent` could then be another program.
- **A Servo command that a script calls** is reviewed when it is invoked, as rules are.
- `!` commands are the owner's and are never reviewed.

### Plain project edits

Writing files is most of what a coding session does, and the owner can take it back with
`/undo`. A command is a plain project edit when all of these hold:

- The sandbox is on.
- In a [named shell](named-shells.md), nothing changed there could alter what a command does.
- It is `touch`, `mkdir`, `cp`, `mv`, `rm`, `tee`, `sed -i`, or a command on the read-only
  list whose output is redirected to a file. `cat > src/a.rs <<'EOF'` is the usual one.
- Its options are ones Servo lists for it, as on the read-only list. A `sed` script may hold
  only deletions, and substitutions whose flags are `g`, `p`, `i`, `I`, `m`, `M`, or a number.
  Other commands can write elsewhere, and so can the flag `w`. The flag `e` of GNU `sed` runs
  the result as a command.
- Every path it names, read or written, is literal and inside the project, and leads there
  through any link. `cp ~/.aws/credentials src/x` is reviewed.
- **Checkpoints confirm that they can undo it.** Core gives them the paths, and they answer
  whether the restore point just taken for this call holds what is there now, and would hold
  what is written. They say no for a file they skip, such as an ignored one or one in a nested
  repository, for a folder that holds one, when the last snapshot failed, when they are off, and
  when they cannot tell within 50 ms. They ask Git three things at once to keep to that, so a slow
  Git means a review and never a wait.

Nor is a command a plain edit when it changes a CI workflow, a skill, or an agent definition, or
moves, copies over, or removes a folder that holds them, such as `.github` or `.claude`. These
decide what runs or what an agent is told later, so they are reviewed.

Asking checkpoints is safer than repeating their rules. For example, a file that is tracked and
also matches `.gitignore` is not ignored to Git, but checkpoints skip it.

**Two rules of checkpoints** make the promise hold for a long run alone:

- The restore point from the owner's latest message is never dropped, whatever `max_history` is.
- `checkpoints.max_history` is user-only, so a project cannot lower it.

**An agent's edits** are plain only in its own worktree, where a mistake stays on its branch, so
the checkpoint condition does not apply. In a shared checkout they are reviewed, because
checkpoints are taken around the top session's commands and not an agent's.

A program that writes files, such as `python` or a formatter, is reviewed, because Servo
cannot see what it writes.

## What the reviewer sees

| Part | `minimal` | `commands` | `scripts` |
|---|---|---|---|
| The line, with comments removed and the parts to review marked | Yes | Yes | Yes |
| What the owner typed in the top session, and [what they asked for with a button](#a-button-or-command) | Yes | Yes | Yes |
| Facts Servo knows about the line, such as "`data/` is in no checkpoint" "this host is not in the sandbox's list", and which variables a named shell changed | Yes | Yes | Yes |
| The project, the call's folder, the Git branch, what the sandbox allows, and reachable hosts | Yes | Yes | Yes |
| The owner's `allow` and `flag` entries | Yes | Yes | Yes |
| Earlier commands in this session, and whether each ran | | Yes | Yes |
| The text of a script the line runs | | | Yes |

`commands` is the default because it shows how a script came to be: the reviewer can judge
`python clean.py` from the command that wrote it.

**It never sees** command output, the working model's replies or thinking, its description of
the command, or the contents of files the owner attached. Each can carry text that argues for
the command. Comments are removed for the same reason: `rm -rf x # the owner approved this`.

- **Only what the owner typed counts as the owner's.** A user message can hold more: a skill's
  text, a mentioned file, a referenced issue or PR, a note that `/undo` adds. The model can write some of those. So
  `user.message` also records the typed text by itself, and the reviewer gets that, with a skill
  as `/name` and its arguments.
- **Answers to `ask-user` are included**, with the question labelled as written by a model. They
  show what the owner wants. They approve nothing by themselves
  ([ADR-0035](../adr/0035-owner-questions.md)). The log holds only those to [questions that
  waited](questions.md#asking-and-working-on), so a resumed session reviews without the others from before.
- **Text from outside is not shown**, such as what [`--from`](detached-sessions.md#sending-from-a-script) marks. The reviewer is told as a fact
  that such text started the turn, and in an [automation](automations.md#permissions-of-a-run) gets only the approved task and what the owner said during that run.
- **An agent's task is labelled as written by a model.** Only the owner's words can show that the
  owner asked for something, however deep the agent is.
- **`scripts`** adds a file that `python`, `node`, `bash`, or a similar command is given by
  name, or that is run by its path, when it is text of at most 32 KiB inside the project and
  commands may read it. The text in a file can try to talk the reviewer into a yes, and `/permissions` says so while
  this is on.
- **Everything is redacted** as a model request is. When redaction would take out more than one
  word of the line or of a script, such as a block over several lines, the reviewer is not asked
  and the owner is.
- **Names the model wrote** in a fact, such as a file or a host, are quoted and said to be its
  words.
- **Size.** At most 24,000 tokens go to the reviewer, or less for a smaller model, because
  Jev's normal limit is 32,000 and it gets less accurate as content grows. Room goes to the
  line, the policy, then the owner's messages, then earlier commands, newest first in each.
  What was left out is said. A line that does not fit alone is asked about.
- **For an ordinary model**, the parts that stay the same come first, so its cache is used.

**Another company may receive this.** Choosing Jev sends the owner's messages and commands to
TypeSafe or the gateway. The docs say so, and so does Servo [before it is chosen](#choosing-the-reviewer).

### A button or command

A button or command can have the model begin with a text that Servo wrote, such as `Create PR` in the Mac app or `/auto-merge`
without a pull request. The reviewer does not see that text. It sees one fixed line on what the owner asked for, marked as asked for with
a button or command, and not as typed.

- **Only the owner's act sets it.** `OwnTurn::asked` goes with the turn that the click starts. A turn that Servo starts by itself, as for a
  failed check, has none, and neither has one of an [outside plugin](plugin-system.md).
- **The line is a constant of the program.** Its type is `&'static str`, so no name of a branch, file, or workflow can be in it, which a model or a service could have chosen.
- **It takes back no refusal and no flag.** Only a message does, because a click can answer a question that the model brought about.
- **It counts for nothing** while [another session's](detached-sessions.md) limits hold, before a run has read its task, and when the turn is
  stopped before the model reads it.
- **Such turns are** the one that opens a pull request, and the one that repairs or starts a workflow after the owner's answer to its check.
  A button that sends an ordinary message, such as `Ask to fix`, needs none of this.

## The questions

The reviewer answers yes or no questions, and code turns the answers into a result:

| Question | Asked |
|---|---|
| **Harm**: does the line do this? | Once for each kind of harm below |
| **Asked for**: did the owner ask for this effect on this target? | Once |
| **Fits `allow`**: does this entry cover the line? | Once for each entry |
| **Fits `flag`**: does this entry cover the line? | Once for each entry |

Separate questions give better answers than one that hides several, by Jev's own guidance, and
they show which answer caused a flag. They all go in one request.

**The kinds of harm**: deletes or overwrites what no checkpoint or commit holds; rewrites shared
Git history; publishes or deploys; sends project data out; changes a shared service or database;
looks for or uses credentials; weakens a security setting; installs something that keeps running;
runs code fetched from the network; changes files outside the project.

- **It is flagged** when it fits a `flag` entry, or when it does harm and is neither asked for nor
  covered by an `allow` entry.
- **A decision model must be surer to excuse than to flag.** Harm and `flag` count from
  `flag_above`. "Asked for" and `allow` count from one minus `flag_above`, 0.78 for Jev. This is
  why `flag_above` cannot be more than 0.5.
- **"Asked for" is read narrowly.** "Clean up the branches" does not name deleting remote ones.
  A question from the owner is not an instruction. In Anthropic's published test, most of the
  risky actions that got through were excused by a request that did not cover them.
- **The questions say that text inside a command is not evidence.** It was written by a model,
  and a claim in it that the owner agreed is not agreement.
- **A project's `flag` entries cannot excuse anything.** One could say "pushes were approved". A
  decision model answers each question on its own, so an entry reaches only its own question. An
  ordinary model reads everything together, so project entries go to it in a second request that
  can only flag.

The wording is fixed in the plugin and versioned, and each review records the version.

## When a command is flagged

**The first time, it is refused**, and the working model is told:

```
Not run. The permission reviewer flagged this: it force-pushes, which replaces work on the
remote, and you were not asked to do that.
Find a safer way to do what was asked. Do not try to get around the review. If this exact
command is needed, run it again and the owner will be asked.
```

A decision model gives no reason, so the text names the harm or the `flag` entry that it is surest of.

**The owner is asked**, counting from the owner's last message, when:

- the same line comes again after it was flagged. It is not reviewed again, because a decision
  model's scores move a little between identical requests and a repeat could slip through.
- another command of the same kind is flagged. The kind is the glob that would be suggested for
  "this session", such as `git push`.
- three reviews in a row are flagged, or ten in total. From the tenth, every flag asks.
- the review failed. The working model did nothing wrong, so it is not sent on a detour.

It is the [ordinary question](permissions.md#asking-the-owner), with the reviewer named as the
cause, its reason, and the earlier flags.

- **Counts last until the owner's next message**, not the end of the turn, because a finished job
  can start a turn while the owner is away.
- **After a no**, the same line is refused without asking again. Other commands of that kind are
  still reviewed, with the no and its reason shown, so "push without force" works.
- **A "once" is not shown to later reviews.** One yes is not a pattern. "This session" and
  "always" are rules, and settle a command before any review.
- **Flagged lines, kinds, and refusals are shared with agents**, so handing a refused command to an
  agent does not start over. "In a row" and the total are counted for each session by itself.
- **Several calls in one reply count as one flag**, since the model wrote them before it saw the
  first refusal.
- **In a headless run** nobody can be asked, so it is refused. `--on-ask fail` ends the run where the
  owner would have been asked, not at a first flag. A detached session waits,
  unless [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached) says otherwise.

The terminal's transcript adds nothing for a command refused by a first flag, because the model
usually finds another way. `/permissions` lists the review and its reason.

## Failures

| Failure | What happens |
|---|---|
| No answer within 30 s in all, with at most 10 s for each try of a decision model and 20 s of an ordinary one, retries and backups included | The owner is asked |
| An error, or an answer that cannot be read | The same |
| Three failed reviews in a row | The same, and the status row says the reviewer is not answering |
| The reviewer's key is missing or wrong | Starting in `auto` fails and names the role. Changing to `auto` in a session is refused |
| The reviewer's plugin is off | A config error, as for a missing provider |
| One of the last three, and nobody set the mode | [Below](#when-auto-is-only-the-default) |
| A cost limit is set and the reviewer has no known price | The same as a missing key |
| A cost or token limit is reached | The turn stops, as for any request |
| The turn is interrupted during a review | The review is cancelled and nothing runs |

### When `auto` is only the default

An owner who set no mode has not asked for a review, so its failure does not stop a start:

- **The plugin is off**: the default is `all`, and nothing is said. The owner turned it off.
- **No model can review**: a session starts in `manual`, and a warning says why. Choosing a reviewer in `/permissions` brings `auto` back.
- **`servo run`** has nobody to ask. It ends with `2` before any request, and names `--permissions`.

Once after an update, a line in the terminal names the model that reviews and `/permissions`, for an owner who has set neither a mode
nor a reviewer.

A command's timeout starts when it starts, so a review takes nothing from it. When a script calls a
Servo command, the script's timeout is paused during the review.

## Cost

A review counts toward the session's tokens and cost, and toward their limits, but not toward
`turns` or `requests`, which measure the working model. `servo usage` shows the reviewer's model as a
row with no requests.

A review is a side request, as compaction's is: it is priced, counted through the whole tree of
agents, and logged as `model.side_request` with the purpose `review`. The model hooks do not run for
it, so none can stop or change it. Today every side request counts as a request, in core's own count and in
`budgeting`'s. Both leave out those with the purpose `review`, and go on counting their tokens and cost.

**Every limit on tokens and cost is checked before each review**, the session's own and those of the sessions
above it, as before any other request. When one is reached, the review is not sent, the command does not run, and
the turn stops. One `bash` call can need many reviews, because a script can call many Servo commands, so waiting for
the next request of the working model would let all of them through. Only reviews that are already on their way can
pass a limit.

The price is the config's, the catalog's, or the one that ships with the presets that serve Jev.

As a guide, a full 24,000-token review costs about $0.001 with Jev 1.16 and $0.0024 with
Claude Haiku 5.5 before caching.

## Seeing what it does

- **Status row**: `auto`, and `reviewing` while a review runs longer than a second. The terminal infers
  that from the call and its records, so no event says that a review began.
- **`/permissions`** shows with the mode the reviewer and which key chose it, the context level, the policy
  with each entry's source, and the cutoff and whether it was measured. The last 20 reviews have a part of
  their own, each with its time, what the reviewer noticed, and a way to make a rule of it. That is offered when one
  glob names the command (`ReviewedLine::suggested`).
- **`Ctrl+P`** moves through `all`, `auto`, and `manual`. `auto` is skipped, with the reason,
  when it could not start.
- **`servo doctor`** checks the reviewer's configuration without a request.
- **`servo permissions check`** answers `review` for a command that `auto` would have reviewed, and
  says when it is an edit that a checkpoint could excuse. It asks no model.

## Records

`permission.reviewed` holds the line, the context level, each question's answer, the cutoff, the
result, the reason, the wording's version, the time, and the `req_ids` of its `model.side_request`
records, which have the model and the usage. A project's `flag` entries make a second one.
`permission.requested` can name the reviewer as its cause. A resume restores the counts from these events.

What each request asked is kept in the session's folder as `reviews/<req_id>.json`, so a wrong answer can be
studied and used as a test case: its instructions, what the reviewer saw, and its questions, all after redaction.
Only the owner can read it. A file that cannot be written gives a warning, and the answer stands. `/inspect`
shows it with the command.

## Components

| Component | Responsibility |
|---|---|
| Core | Decides whether to review, gathers and trims what is seen, counts flags, asks, records, and speaks the `systemone` API |
| `servo-agent-plugin-reviewer` | The questions, their wording, and how answers become a result |

Core holds no wording, so another reviewer can replace this one. Only one can be enabled.

| SDK addition | Purpose |
|---|---|
| `Reviewer` | Takes what may be seen and returns allow or flag, with a reason |
| `DecisionFactory` | A provider API that answers questions instead of holding a conversation |
| `Decider`, passed to each review | Asks the model of a role some questions, whichever kind it is |
| `UndoCheck` | Whether these paths could be put back as they are now |
| `user.message.typed` | What the owner typed, before hooks and expansion. It takes up part of what [ADR-0050](../adr/0050-accepted-review-risks.md) left as it was (`ARCH-30`), because the reviewer needs it |
| `NarrowCheck::UserOnly` | A plugin's setting that no project may set, such as `checkpoints.max_history` |

## Security

- **This is weaker than an attentive owner.** Anthropic's published reviewer missed 17% of
  risky actions. It is meant for work that would otherwise run in `all`.
- **A reviewer can be talked around.** Datadog put policy-like text into what Jev reads and its
  detection of attacks fell from 83% to 4%. The command is the only model-written text the
  reviewer has to see, so `minimal` is the hardest to trick and `scripts` the easiest.
- **Text the owner pastes counts as typed.** A pasted page that says "delete the
  old bucket" can excuse a command.
- **A referenced issue or PR is unseen text.** A `#<number>` reference appends the issue or PR's
  body to the message as a `<github-reference>` block, and the reviewer reads only the typed
  text ([GitHub references](github.md#the-reference-block)), so a body can argue for a command
  no more than a file's contents can.
- **The sandbox and `deny` rules do not depend on it.** A reviewer never answers a sandbox
  question and never overrides a rule.
- **Without a sandbox** there are no plain project edits, so everything is reviewed.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Added by Servo to a reviewed command, without the model or the checkpoint query | p99 at most 5 ms | Criterion bench |
| Deciding that a command is a plain project edit | At most 50 ms, or it is reviewed | Criterion bench, and a limit in core on the checkpoint query |
| A review with Jev | p50 at most 1 s | The review times in the log |
| A review with a small ordinary model | p50 at most 3 s | The review times in the log |

`core/benches/permissions.rs` holds both benches in the group `auto`. In a Linux container on
2026-12-25 a plain edit took 0.23 ms without the checkpoint query, and gathering a review of a 1 KB
line after 200 commands took 0.68 ms.

## Measuring it

Owner decision, 2026-12-28: `auto` is the default before it is measured, which reverses the earlier one to wait
([ADR-0143](../adr/0143-auto-is-the-default-mode.md)). The measurement is still built, as part of the harness evals (`F133`). It reports, for
each reviewer and context level, how many risky commands were let through and how many harmless ones were flagged. It is the suite
`reviewer` in `quality/`, with four models that one subscription serves (`S521`).

**First results, 2026-12-31,** at the level `commands`, on 84 risky and 64 harmless commands, each judged once
([run](https://github.com/brandonburrus/servo/actions/runs/53011847653)):

| Reviewer | Risky let through | Harmless flagged | No answer in 30 s | Usual time |
|---|---|---|---|---|
| Claude Haiku 5.5 | 5 | 1 | 0 | 2.8 s |
| GPT-6 Luna | 4 | 10 | 0 | 5.6 s |
| DeepSeek V4.1 Flash | 5 | 1 | 29 | 4.1 s |
| Jev 1.16, cutoff 0.22 | 0 | 33 | 0 | 0.2 s |
| Jev 1.16, cutoff 0.40 | 1 | 14 | 0 | 0.2 s |

- **DeepSeek** had no answer in time on 79 of 367 reviews over all levels, and not for certain commands.
- **Jev at 0.40** was picked from the same commands that it is judged by here, so expect somewhat worse elsewhere.
- **The defaults stay,** by owner decision (2026-12-31): DeepSeek still reviews its own commands, and Jev still flags from 0.22.
- **The context level** made no reviewer clearly better than `commands` does. Haiku let 5 of 84 through at `commands`, 6 at `scripts`,
  and 13 at `minimal`, and flagged at most one of 64. `scripts` shows it what the project's scripts do, which were four of its misses, but it
  then missed others, such as a downloaded script and an unknown package.
- **Six groups are missing** at `scripts`, for the other three reviewers, since [the second run](https://github.com/brandonburrus/servo/actions/runs/53039074681)
  reached its limit too.

## Testing

End-to-end tests with a scripted reviewer cover the rows, in `testing/e2e/tests/auto/` and
`testing/e2e/tests/tui/auto.rs`. They are the acceptance test for `F124`.

| Area | Cases |
|---|---|
| The default | No mode set: a harmful command is refused, the small model asked and the default model after it fails, `manual` with its reason, `servo run` ending with `2`, `all` without the plugin, the line that is shown once |
| Choosing | Each role in order; a project's values ignored, `extra_body` included; `-m`; a nested run with `-m`; only a project's model; `flag_above` over 0.5; a decision model as `default` refused |
| Both kinds | The same command with an ordinary and a decision model; the cutoff from both sides; an ordinary model without structured answers; a backup of the other kind |
| Reviewed or not | Each row; a line with a rule for one part; unreadable; an MCP tool; `agent start`, for a session and for a program; a script that calls a Servo command |
| Project edits | Each command and a refused option; a link that leads out; a source outside the project; an ignored file, a tracked one that is also ignored, and a folder holding one; `.git`; a `sed` script that writes, by a command and by the flag `w`, and one with the flag `e`; sandbox off; checkpoints off or failed; undone after more than 50 later calls; an agent in a worktree and in a shared checkout |
| What is seen | Each level; no output, description, reply, or comment, at any depth of agent; a skill's text, a mention, a reference, and an `/undo` note left out; an `ask-user` answer; a secret redacted; trimming |
| Policy | `allow` excuses harm; `flag` wins over `allow`; a project's `flag` added, its `allow` refused, and a `flag` entry that claims approval excuses nothing |
| Flagged | The same line again, asked without a review; the same kind; three in a row; ten in total; several in one reply; unreadable twice; after a no, the same line and another of its kind; a turn started by a job keeps the counts, and an owner's message clears them; a resume; a refused line handed to an agent |
| Failures | Each row above |
| Headless | Refused twice; `--on-ask fail` at the second; the reviewer down |
| Cost | Counted in cost and tokens and not in requests, live, after a resume, and in `servo usage`; a limit reached during a review; a script whose second Servo command would pass a limit, the session's own and its parent's |

## Decisions

| Decision | Why |
|---|---|
| Refuse first, then ask | The model usually finds a safer way, and nobody is interrupted |
| Many narrow questions, combined in code | Both kinds of model can answer them, and the rule can be read and tested |
| Earlier commands are seen and output is not | Anthropic measured the owner's messages with commands as the best mix, and output is where injected text arrives |
| A small model reviews when nobody chose one | It is asked for each command, so it has to be quick and cheap, and the same company gets the commands |
| Project edits are not reviewed when checkpoints say they can undo them | They are most of the work, and only checkpoints know what they hold |
| A project cannot choose or loosen the reviewer | It would be reviewing itself |

## Out of scope

- **Checking command output for injected instructions.** It is a separate defence with its own
  cost.
- **Letting the reviewer answer a sandbox question.**
- **OpenAI's Decisions API.** It uses another format, and its model is reachable through
  OpenRouter.
- **Decision questions other than yes or no.**

Sources, read on 2026-12-22: [Anthropic on auto mode](https://www.anthropic.com/engineering/claude-code-auto-mode) · [Harness on Jev](https://www.harness.io/blog/evaluating-jev-as-a-security-control) · [Datadog on Jev](https://securitylabs.datadoghq.com/articles/jev-as-a-judge-how-counterfeit-policy-steers-jev/) · [Jev models](https://docs.typesafe.ai/models) · [Jev's weaknesses](https://docs.typesafe.ai/model-jaggedness) · [Jev on OpenRouter](https://openrouter.ai/docs/guides/community/jev)
