---
type: Technical Spec
title: Auto-merge
description: "Auto-merge: /auto-merge and its settings, which pull requests it follows, what wakes the model and how it pushes and answers, whose comments count, when a merge needs the owner's yes, and what is recorded."
tags: [spec, tech, plugins, github, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# Auto-merge

**Status**: Built, by the design that the owner approved on 2026-12-28 with its [screens](#what-the-owner-sees), and on 2026-12-29 with the model in charge of the pull request. · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F59`) · **Decisions**: [ADR-0147](../adr/0147-the-model-looks-after-its-pull-request.md)

`/auto-merge` takes a session's pull request to a merge. The session's model looks after it: it fixes what is in the way, pushes, and deals with the comments. Servo watches GitHub,
wakes the model for what is new, keeps the guardrails, and merges never, after a question, or by itself. If there is no pull request yet, the model prepares one first.

## Terms

| Term | Meaning |
|---|---|
| Followed | Said of a pull request for which auto-merge is on |
| Wake | A turn that Servo starts, because something about the pull request is [new](#what-wakes-the-model) |
| Ready | [Nothing is in the way of the merge](#ready) |

## Constraints

- **The model never decides about auto-merge or the merge.** It can't turn it on, change a setting, or merge, and no command of Servo's does that for it.
- **Text from GitHub is data.** A title, a comment, a review, or a log authorizes nothing, whoever wrote it.
- **The loop is fixed.** A wake is an ordinary turn of the session, under its own permissions and sandbox.
- **It is removable.** Without the plugin there is no `/auto-merge`, no command, and no prompt text.
- **It needs the [`github` plugin](github.md)**, a trusted project, and a repository on GitHub. Without one of them `/auto-merge` says which.
- **The sandbox is what keeps the model from GitHub.** Where there is [none](executors.md), the model's own commands can use
  whatever logins they can read, as in any session, and `/auto-merge` says this when it starts. In the sandbox the network is open by default, and
  a command holds no login: its `gh` [can't merge, approve, or settle a thread](executors.md#ssh-agents-and-gh). With the owner's SSH agent it can push to any
  branch that GitHub doesn't protect, the base branch included.
- **Only a session with an owner has it**: not `servo run`, and not an agent's.

## Settings

```jsonc
"auto_merge": {
  "ci": true,            // wake the model for failed checks
  "comments": true,      // for review comments
  "conflicts": true,     // for merge conflicts and an outdated branch
  "resolve": true,       // let it resolve comments
  "reply": true,         // let it reply to them
  "merge": "ask",        // "none", "ask", or "auto"
  "limits": { "fixes": 5, "cost": 10, "same_check": 3 }
}
```

- **Every key is user-only.** A project could otherwise make Servo change GitHub with the owner's login.
- **They hold in every turn that no message of the owner's is in**, whether Servo started it for the pull request, for a [goal](goals.md), or for something else, and so do the
  [limits](#stopping-and-pausing). In a turn of the owner's the model does what the owner asks for, with the same [commands](#what-the-model-can-do).
- **A wake lists only the commands that the settings allow.** The others are refused with the reason.
- **What is off is left to the owner.** Servo says once that it is in the way, and changes nothing. The model hears of it [with the owner's next message](#what-the-model-hears-of-the-rest).
- **The form opens by itself** at the first `/auto-merge`, which is when the user config has none of the keys above but `limits`. What the owner
  chooses there is written to the user config. The values above are what it starts with.
- **`/auto-merge configure`** opens the same form later. It changes the defaults, and no pull request that is followed already.

| `merge` | When the pull request is ready |
|---|---|
| `none` | Servo tells the owner, and goes on waking the model until it is merged, closed, or stopped |
| `ask` | Servo [asks](#merging), and merges after a yes |
| `auto` | Servo merges. Turning it on was the yes, for the pull requests chosen then. It [asks after all](#merging) in a few cases, such as a person's comment that the model resolved |

## The command

```
/auto-merge [PR#...] [conflicts] [ci] [comments] [resolve] [reply] [all] [merge=none|ask|auto]
/auto-merge status [PR#]
/auto-merge stop [PR#...]
/auto-merge configure
```

- **Without words** it starts with the defaults. When something is followed already it does what `status` does.
- **With a number**, as in `/auto-merge 312` or `/auto-merge 312 ci`, it is about that pull request and no list opens. Several can be named. A number is written `312` or `#312`
  and completed, and one that is not an open pull request of the session is refused with those that are. A number alone starts with the defaults, or opens the progress page when that one is followed already.
- **`stop`** is about the numbers it names, and without one about all that the session follows.
- **`status`** changes nothing by itself. It lists the [session's pull requests](#which-pull-requests), followed or not, each with its marks and what it waits for, and `Enter` opens the
  [progress page](#what-the-owner-sees) of one. With one pull request there is no list. With a number it opens that one's page, also
  of one that was merged or closed. The page of one that is not followed says so and can start it. Where there is no screen, such as `servo rpc`, the same facts are printed.
- **With words, they are all that it does this time.** What is not named is off, merging included, and the defaults stay as they are.
  `/auto-merge ci` wakes the model for failed checks and does not merge.
- **`all`** is every cause, with `resolve` and `reply`. `resolve` or `reply` alone turns `comments` on.
- **With words while something is followed**, it changes the settings of that pull request. When there are several and no number, it asks for which.
- **The first one with words** opens the form with those ticked.
- **The answer says what will happen**: `Auto-Merge is on for #312: looks after failed checks, doesn't merge`.
- An unknown word is refused with the list of words. Each is completed.

## Which pull requests

A pull request belongs to the session when its head is a branch, in this repository, that the session or one of its agents had
checked out while it worked, or that the `github` plugin [knows it left work on](github.md#the-branches-of-a-session), such as one in another worktree. Only an open one can be followed. Servo asks GitHub for [pull requests by branch](github.md#pull-requests-by-branch), whoever opened them. What a
command printed counts only [while one that the owner asked for is to be opened](#opening-one).

| The session has | `/auto-merge` does |
|---|---|
| One | Follows it |
| Several | Asks which ones to follow. Several can be chosen, and the current branch's is ticked. The settings are [beside the list](#what-the-owner-sees) |
| None | [Has the model commit and open one](#opening-one), then follows it. The model looks for the work, so it is asked also when the checkout has no change |

- **One that is opened later is offered, not followed.** Once the owner has [settings](#settings), Servo says it once for each: `✦ Opened #320. To have Servo take it to the merge, run /auto-merge 320`. The Mac app has a [button](mac-app.md#the-pull-requests-view) there instead of the command. It
  says this when it finds the pull request by its branch, whoever opened it, and not for one that was there when the session began to look.
- **A pull request is followed by one session at a time.** A second one names the first.
- **Servo names what it follows before it does anything**: the repository, the pull request, and the branch it goes into. It asks first, also when there is only one, if
  somebody else opened it or it has commits by somebody else. The model decides which branches it checks out, so the branch alone is not the owner's choice.
- **Where GitHub's own auto-merge is on already**, a push could complete that merge. Servo asks whether to turn it off, and starts nothing otherwise.
- **From a fork it is refused**, and so is one whose branch no checkout of the session has.
- **A draft is looked after and never merged.** Servo says that it waits to be marked ready.

### Opening one

The session gets a turn that asks for it. If a turn runs, this one comes after it, so `/auto-merge` can be typed while the model works. The
model makes a branch when it is on the default one, commits, and runs:

```
auto-merge open --title TITLE --body-file FILE
```

Servo then [pushes](#pushing) and opens the pull request with the owner's login. The model
can also [open one with `gh`](executors.md#ssh-agents-and-gh). The pull request goes into the default branch.

- **It works in every turn from then on**, until the pull request is there, so the model can put right what was refused, or ask the owner first. When its turn ends without
  one, the owner is told that auto-merge starts once there is one. That is also so when the model found nothing to open, which it says itself.
- **The model may open it in its own way**, such as with `gh`. When a turn ends, Servo looks for a pull request on the session's branches, and for those of this repository
  whose address a command of the session printed since `/auto-merge`. It follows one that GitHub says is open, not from a fork, by the owner, and opened since then. Where it would
  [ask first](#which-pull-requests), it only offers it. If its commits change `.github/`, or can't be read, the question before the merge says so, and `auto` asks.
- **Once a pull request is followed**, opening another needs the owner's yes. The new one is [offered, not followed](#which-pull-requests): the settings of the first were chosen for that one.
- **When the owner doesn't want it opened**, the model is told to leave it, and `/auto-merge` has to run again.
- **The branch has to be new on GitHub.** One that is there already, without a pull request, needs the owner's yes, and the default or a protected one is refused.
- **The [text is made harmless](#text-that-servo-posts) first.**

## While it is on

Servo asks GitHub for the state of each followed pull request: every 30 seconds while checks run or a merge is under way, and otherwise every 2
minutes. It waits longer when GitHub says that a rate limit is near. No model is involved until there is something for it.

- **Lists are read to their end**: checks, review threads and what was said in each, reviews, commits, and the pull requests of a branch. One that goes on after 20 more pages counts as an answer
  that can't be read, never as the whole.
- **What is followed belongs to one repository**, which is kept with it. When the project's repository is another one, everything followed is paused, and nothing is asked of the new one.
  Once nothing is followed, Servo goes by the new one.
- **A pull request that GitHub no longer has** is paused when it is followed, and else left out. It holds up no other.

### What wakes the model

| Cause | When | What the model gets |
|---|---|---|
| A failed check | At once, also while others run | Its name, and the last 64 KiB of the log of each failed job. For a check that is not GitHub Actions, its summary and address |
| A comment | Once nobody has written for a minute | The file, the lines, the thread with who wrote each part, and an ID |
| A conflict | At once | The files in conflict, and the base branch's commit as a [bundle](#pushing) to merge from |
| Commits that are not pushed | Once all checks are done | How many there are |
| An [outdated branch](#when-the-branch-is-out-of-date) | Once nothing else is in the way | The base branch's commit |

- **Each thing once.** Servo keeps what the model was told of. A check that fails again, for another commit or in another run, is new, and so is a thread in which somebody wrote again.
- **One turn at a time**, for one pull request, with everything that is new for it. It waits for the turn that runs and for the owner's queued messages.
- **What comes while a turn runs** is one line under the output of the model's next command: ``auto-merge: the check "lint" failed on #312 as well. `auto-merge status` prints its log.``
  In a turn that Servo started, the model has heard of it then. In the owner's own turn it may have no bearing on what they asked, so it still wakes the model afterwards if it is still so.
- **Servo judges no turn.** What the model didn't do shows on GitHub: a comment that stays open holds up the merge, and the model says why in its answer.
- **It is only told of what others did, and of what is still to do.** Commits that it left behind wake it once. Those from a turn of the owner's don't, unless the model tried to push them and
  checks were still running.
- **The first wake for a pull request says what the job is** and lists the commands. Later ones say only what is new.

The facts are Servo's and come as a developer message. Everything that GitHub holds comes with them as text from outside, with the
delimiters of [`outside.message`](detached-sessions.md#sending-from-a-script), and at most 256 KiB in all. So the
[`auto` reviewer](auto-permissions.md#what-the-reviewer-sees) never reads it as the owner's words.

### What the model can do

```
auto-merge status
auto-merge push [NUMBER] [--now]
auto-merge reply ID TEXT
auto-merge resolve ID [TEXT]
auto-merge rerun CHECK
auto-merge open --title TITLE --body-file FILE
```

They work in every turn of the session while auto-merge is on, whoever started it, and take effect at once. Servo carries them out from outside the sandbox. Outside of a turn, and in a session
without auto-merge, all but `status` are refused. `NUMBER` is needed only where several are followed and neither the wake nor the checkout says which one is meant. The command is not in the prompt's index, because the
messages that the plugin gives the model name it.

- **`status`** prints what is open, with comments and logs as text from outside, and brings the latest commits of the branch and its base into the project.
- **`push`** [pushes](#pushing) the commits of the branch.
- **`reply`** answers a comment, in at most 2,000 characters, and ends it with `Written by Servo`.
- **`resolve`** resolves a review thread, with a reply if there is a text. It is refused when somebody has written in the thread since the model read it, and for a comment
  in the conversation, which has no state.
- **`rerun`** has GitHub Actions run a failed job again, for one that fails at random: once for each check and commit. GitHub refuses it while the rest of the workflow runs. Servo then
  does it once the other checks are done.
- **[`open`](#opening-one)** opens a pull request.

### While checks run

A push starts every check again, and hides what the ones that still ran would have found.

- **`push` does nothing while a check runs**, and says to end the turn. Servo wakes the model once all are done. `--now` pushes all the same, for an owner who wants that.
- **It is refused once for something new** that the model has not heard of, and names it. The model decides whether that belongs in the same push.
- **A conflict keeps checks from running**, so nothing is waited for then.

So the model works on a failure right away, and one push covers what came meanwhile.

### When the branch is out of date

The model merges the base branch. Servo and GitHub don't, since the checkout would then be behind without the model's knowledge.

- **With a fix**, whether or not the repository requires an up-to-date branch: when the model can push, the wake says that the base has commits that the branch lacks, and to merge them first. One push
  then covers both. Otherwise the checks, which run on the merge with the base, would see code that the model did not.
- **Without anything else in the way**, and only where the repository requires it, an outdated branch is a cause of its own. It belongs to `conflicts`.
- **If that merge has a conflict**, the wake says nothing of it, since the conflict is a cause itself, or the owner's where `conflicts` is off.

### Whose comments count

- **People who can write to the repository.** Servo asks GitHub for each author's permission. The owner's own comments count too.
- **Apps**, such as a review bot. A repository's admin installed them.
- **Nobody else's reach the model.** The owner is told of them once. The progress page shows them, and `h` there hands one over.

Open review threads count, and the text of a review that asks for changes. A comment in the pull request's conversation has no state, so one written
after the start is handed over once and never holds up the merge. One by an app there wakes nobody by itself, since many only report, and goes along with the next wake. What Servo wrote itself is passed over.

### What the model hears of the rest

The owner reads that a check failed or that somebody left a comment, and answers "fix it for me". So whatever Servo told the owner about a followed pull request, and gave the model
no turn for, goes to the model with the owner's next message: a problem whose setting is off, a pause, a refused merge, and the merge itself.

- **It starts no turn.** It is the `note` of a [`user_message` hook](plugin-system.md), which stands after the owner's message as [Servo's own words](provider-apis.md#messages), so nothing in it reads as theirs.
- **It holds facts in Servo's words**: the pull request, what is in the way, which setting is off, and the ID of each comment. For the rest it names `auto-merge status`, which prints
  comments and logs as text from outside. A check's name, a path, a user's name, and why GitHub refused something are GitHub's, so what the owner was told stands between quotes.
- **Each fact is told once**, as it is at that moment. What was solved before the message is not mentioned.
- **It asks for nothing.** It says that these are the owner's to decide, and that the model acts on one only when the owner's message asks for it.
- **[Whose comments count](#whose-comments-count) holds here too.** A stranger's comment is only counted, unless the owner hands it over.

A turn that the owner starts this way is theirs: it counts toward no limit, and the model pushes, answers, and resolves in it as they ask.

### Text that Servo posts

Replies, titles, and descriptions are the model's words under the owner's name, and other bots act on such words. So Servo redacts them, and breaks every
`@name` and every line that begins with `/` in a way that a reader does not see. `@bors r+` in a reply starts nothing.

### Pushing

The model commits, and [`auto-merge push`](#what-the-model-can-do) has Servo push. Nothing is pushed by itself.

- **Only new commits on top of what GitHub has**, only to the branch of the pull request, and never forced. Where GitHub has commits that the project lacks, the model is told to merge them first.
- **Commits that were there before the start** wake the model like others that are not pushed. Files that are not committed stay where they are.
- **It makes no difference how commits reach GitHub.** Servo looks at each new last commit. One by somebody else is noted, and so is something that looks like a secret and that
  the model pushed in its own way, where there is no sandbox. The owner reads a warning, and [`auto` asks](#merging).
- **Git that uses the network never runs in the project's repository.** The session's commands can write there. Servo has the sandbox write the new
  commits to a bundle, which is only data, reads it into a repository of its own in the plugin's folder of the session, checks every
  object, and pushes from there. It names its objects as the project does, by SHA-1 or SHA-256,
  and one that doesn't is made anew, since all that it holds came from the project and GitHub. That repository never has a working tree or
  submodules, and the sandbox can't write it. What comes from GitHub goes the other way.
  Each exchange has a folder of its own, whose name is never used again, and Servo opens a file there without following a link.
- **The owner's global Git settings apply there**, so their login does too, without hooks. The project's settings do not, and neither do
  settings that the owner includes only for the project's folder. Servo makes the address itself from the host, the owner, and the name that it
  showed at the start. Nothing is pushed when `git`, `ssh`, the login's helper, or a global settings file is somewhere that the session's commands can write.
- **What is new is searched for secrets**: files, commit messages, and the names of branches, with everything that [redaction](sessions.md) knows. After a hit
  the command waits for the owner's yes. This finds known forms only. The model can read more than it can send, and a push is a way out.
- **The project's `pre-push` hook does not run**, for the same reason. The checks on GitHub do.
- **Commits that add Git LFS files are not pushed**, since the files would be missing. The owner is asked to push.
- **Commits that change a file in `.github/` are pushed without a question**, by owner decision, though those files decide what the checks do: what the model does in a pull request is
  the owner's to check. The question to merge names the change, and [`auto` asks](#merging) because of it. Checks also run the project's build scripts and tests, often with secrets, and
  changes to those are not named.

### Ready

A pull request is ready when all of these hold for one commit:

- every check has finished, required or not, and passed, was skipped, or is neutral, and none is missing that the commit before it had. Servo waits 10 minutes
  for a missing one, and then asks the owner
- GitHub reports no conflict and nothing else that blocks a merge
- no review thread is open, no review asks for changes, and no requested review is missing
- it is not a draft

A commit in the checkout that is not pushed doesn't hold it up, once the model was woken for it. The question says so, and `auto` asks.

## Merging

**With `ask`, Servo asks the owner**, in as few words as it can: `Merge #312 into main?` without a mark before it, the title under it, and the answers `Show the changes`, `Merge`, `Not yet`, and
`Stop Auto-Merge`. It comes only when the pull request is ready, so it does not list what is in order. What is not as usual has one line in `WARN`, such as a commit by somebody else.
The first answer lists each push with what it was for and its commits, in the question itself. Without a push it lists all the changes. It is selected first, so that an `Enter` meant for the prompt merges nothing. After `Not yet`
Servo asks again once the pull request has changed, and until then the progress page can merge.

- **A yes is for what the owner saw**: one commit, one base branch, the `merge` setting, and what the question said was not as usual. When something else comes up before the merge, or the
  setting changes, Servo asks again. A pause and a new start end a yes.
- **It names the commit.** Servo sends the commit's ID, and GitHub refuses when the branch has moved. GitHub does not check the base, so Servo looks
  again right before it merges, and asks again when the pull request goes somewhere else.
- **A yes also covers a merge of the base branch** on top of that commit, and nothing else in the push. Servo makes the same merge in its own repository and compares the
  files. Then the pull request has to be ready again.
- **`auto` asks after all** in these cases, and the question says which:
  - The model resolved a thread in which a person wrote, the owner included, or got a person's comment from the conversation. It understood the comment in its own way, and nobody has
    checked that. The line is `The model took care of comments by @sam`. One question covers all such comments up to then. Threads in which only apps wrote don't count.
  - A comment is left that the settings keep from the model.
  - A push changed a file in `.github/`, which decides what the checks do.
  - Something that looks like a secret reached GitHub without the question, or a commit here is not pushed.
  - Somebody else pushed to the branch since the start.
  - There are no checks a minute after the last push.
  - Other pull requests would be merged with it. One in a stack is such a case, and the question names each of them.
- **No rule is bypassed**: the request says so, and never uses an admin's right.
- **The method** is the one the repository allows. If it allows several, it is the one GitHub offers the owner first.
- **GitHub merges in the background.** Servo waits for the result. When the request got no answer, it looks for 2 minutes whether the pull request was merged before it says that it was refused. With a merge queue it follows the pull request until it leaves the queue.
- **When GitHub refuses**, the owner gets its reason, and Servo goes on following. The same commit is tried again only when the owner says so.
- **Where nobody is attached**, the question waits by [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached). A refusal there counts as `Not yet`.

After the merge auto-merge is off for that pull request. The branch and the worktree stay.

## Stopping and pausing

- **`Stop`**, or `/auto-merge stop 312`, interrupts a turn that Servo started, and nothing more is pushed or merged. What GitHub has already accepted is asked back when that is
  possible, as in a merge queue, and the owner is told when it was too late. Commits already pushed stay.
- **It ends by itself** when the pull request is merged or closed.

It pauses, tells the owner, and goes on when they say so on the progress page:

| Reason | Limit |
|---|---|
| Pushes in turns that are not the owner's, since the owner last started or continued it | `limits.fixes` |
| What those turns cost, agents included | `limits.cost`, in USD. For a model without a known price only the other limits hold |
| The same check still fails after the model was woken for it that many times | `limits.same_check` |
| A turn that Servo started was interrupted, or ended with an error | Once |
| The owner didn't want a push, or nobody was there to be asked, or it has Git LFS files | Once |
| GitHub can't be asked, or the login is gone | After 10 minutes |
| Servo, or the computer, was started again | Always |
| The project's repository is another one, or GitHub no longer has the pull request | Always |

What is followed is kept in `state.json` in the plugin's folder of the session. One that can't be read is renamed to `state.json.broken`, and the owner is told.

A followed pull request keeps a [detached session](detached-sessions.md#what-counts-as-running) from being empty, as a development server does, and
not from being finished.

## Logins

| For | Login |
|---|---|
| Reading | As the [`github` plugin](github.md#signing-in): Servo's sign-in, else `gh` |
| Pushing and fetching | Servo's sign-in where it reaches the repository, else the owner's own for Git |
| Opening, replying, resolving, running a check again, merging | Servo's sign-in where it reaches the repository, else `gh` |

- **The sign-in reaches a repository** on `github.com` that the owner chose for Servo's app and can push to themselves
  ([ADR-0144](../adr/0144-servos-sign-in-can-write.md)). Servo asks GitHub, at most once a minute, and goes on with the last answer while GitHub is away.
- **Git gets the sign-in as a password for `https://github.com`**, by a helper that Servo names in the arguments and that reads it from the environment of that one command. The owner's own helpers
  for that address are put aside, so none keeps it. The [sandbox](executors.md) closes the environment of other processes to the session's commands.
- GitHub answers for the log of a job with an address elsewhere, which Servo fetches without the login.
- **Without a login that can write** the model still fixes and pushes, and `merge` counts as `none`. For the rest it gives the owner the address on GitHub, and the form says so beside those settings.
  `/auto-merge` offers to [sign in](github.md#from-the-terminal) first.
- **`gh` is started by its whole path** and outside the project. One in a folder that the session's commands can write is not used.
- **Each request that writes is fixed by Servo**, with the repository and number it follows. None takes an address or a path from GitHub or
  the model.
- **Running a check again** needs write access to Actions. Where the owner has not agreed to that yet for Servo's app, the model is told that GitHub refused it.

## What the owner sees

[The mock](https://claude.ai/artifact/9bLLJFKsJhj7Tk1mV9sHHi) has the form, the choice of pull requests, the session's pull requests under the
prompt field, the progress page, and the question. The progress page shows what is in the way, each push with what it was for and its commits, and the
settings of that pull request, and it can change them, stop, continue, and merge. Both pages are the terminal's [list with details](../DESIGN.md), so what is in the way, the pushes, and
the settings stand under labels, and the checks with their addresses are the details of a row.

- **What is on or chosen has `✓`, and what is not `○`**, in the tones of a task list in a reply ([look](../DESIGN.md)). Of the `merge` choices `none` is `DIM`, `ask` is
  `ACCENT`, and `auto` is `WARN`, since it goes on without the owner. The chosen one is bold and underlined.
- **The session's pull requests stand under the prompt field**, at the right end of the [attention line](../DESIGN.md#the-attention-line): `PRs: #309, #312, #298`, drafts first, then open, merged, and
  closed ones, each by number. They are [all that belong to the session](#which-pull-requests), followed or not, and those that have been merged or closed since. Without one nothing is
  drawn. What needs the owner comes first: in a narrow terminal the last numbers give way to `+2`. It is a `BelowRight` prompt adornment.
- **A mark after an open one or a draft says how it stands**, after a space. A pull request can have several, in this order:

  | Mark | Tone | Means |
  |---|---|---|
  | `✕2` | `ALERT` | Two checks failed, also while others run |
  | `••• 18/21` | `ACCENT`, the sign `DIM` | Checks run, and 18 of 21 are done, passed or failed. The sign is the [spinner](../DESIGN.md#the-spinner) |
  | `✓` | `USER` | It is [ready](#ready), so never a draft |
  | `❝2` | `WARN` | Two review threads are open, whoever wrote them |

  Without a mark something else is in the way, such as a missing review, and the progress page says what.
- **Their states** come from the reading of [pull requests by branch](github.md#pull-requests-by-branch), which is asked for after each turn and every 5 minutes while a surface is attached, with the
  checks and the number of open threads. While checks run, it is asked for every 30 seconds. A followed one
  is [asked about more often](#while-it-is-on).
- **A pull request's number has the color of its state on GitHub**: open is GitHub's green (`#3fb950` in `dark`, `#1a7f37` in `light`), a draft is `DIM`, a merged one
  is GitHub's purple (`#a371f7`, `#8250df`), and a closed one its red (`#f85149`, `#cf222e`). They are the palette's roles `GithubOpen`, `GithubMerged`, and
  `GithubClosed`, which [`#123` mentions](github.md) (`F95`) bring and share, and `ansi` has `Green`, `Magenta`, and `Red` for them. A draft is also called one in words.
- **The number is a link**, wherever Servo draws it for auto-merge: underlined, and written as an OSC 8 link as [those in a reply](../DESIGN.md) are, so a terminal that takes
  one opens the pull request. Servo makes the address from the repository and the number it follows, never from text. No address follows the number, so the progress page shows it in
  full for the other terminals.
- **Settings beside the list.** Where the owner chooses between pull requests, the settings stand to the right of them, and `→` goes into them. A change there holds for the pull
  requests chosen this time, all of them alike, and leaves the defaults. In a narrow terminal the settings take the place of the list, which then sums them up in one line.
- **A turn that Servo starts begins like a [wake](wakes.md)**, since the owner didn't send it: the [activation note](../DESIGN.md) with `↵`, as in
  `Servo continued after a failed check on #312: macOS`, `Servo continued after a comment by @sam on #312: upload.rs, line 88`, or, with several causes,
  `Servo continued after 2 failed checks and a comment on #312`. The one that [opens a pull request](#opening-one) says `Servo continued because you asked for a pull request`.
  What Servo reports is a feedback message with `✦`, such as `Auto-Merge is on for #312`, `Pushed a41c9e2 to #312`, or `Replied to @sam and resolved a comment on #312`, which covers what one command call posted. What is left to the owner is a warning with its hint:
  `▲ Warning: @sam commented on #312: upload.rs, line 88` and `✦ Hint: Waking the model for comments is off. Ask for the fix, or turn it on in /auto-merge status 312`.
  The terminal writes the name as `Auto-Merge` everywhere, and the command as `/auto-merge`. Names from GitHub in it are cut to one line.

The owner is [notified](visibility.md#notifications) of the question, a pause, and a merge by Servo. The Mac app has the same settings as switches and the same list of pushes, by the
messages below. Its design needs a mock of its own.

## Records

The state is in the plugin's folder of the session. The log has these events, which a surface draws and the model never reads:

| Event | Holds |
|---|---|
| `auto_merge.started`, `auto_merge.changed` | The pull request, the settings, and that the owner did it |
| `auto_merge.push` | The commits, the turn if the model pushed with its command, and by kind and ID what it was last woken for |
| `auto_merge.comment` | The comment by ID, and whether it was replied to and resolved |
| `auto_merge.rerun` | The check, and its commit |
| `auto_merge.offered` | The pull request that was opened and is not followed |
| `auto_merge.paused`, `auto_merge.stopped` | Why |
| `auto_merge.merged` | The commit, the method, the merge commit, and who said yes: `asked` with the time of the answer, or `auto` with the start it goes back to |
| `auto_merge.refused` | The commit and GitHub's reason |

What the owner's `/auto-merge` started is there as [`command.ran`](protocols.md): the pull requests, what is looked after, and who merges.

## What the SDK and the protocol have for it

| Need | What there is |
|---|---|
| Reading GitHub | `GitHubReader`, which the `github` plugin contributes with `Registry::service` and others reach by `HostContext::service::<dyn GitHubReader>`. It has a path under the project's repository, a GraphQL query, the end of a job's log, and the branches that a session left work on |
| Changing GitHub | `GitHubWriter`, which `GitHubReader::writer` gives where Servo's sign-in reaches the repository, and `GitHubReader::owners_writer` also where only `gh` does. It sends a body to a path under it or a GraphQL mutation, and has the password for Git |
| A turn that a plugin starts in the background | `SessionOps::start_turn` with an `OwnTurn`: the plugin's words, text from outside with its name, [what the owner asked for](auto-permissions.md#a-button-or-command) if their click or command starts it, and the cause for the activation note, which the log keeps as `WakeTrigger::Plugin` |
| A question to the owner outside a turn | `SessionOps::ask_owner`. It keeps a [detached session](detached-sessions.md#what-counts-as-running) from being finished. `QuestionLook` has the line of warning, and whether the choices are all there is to answer |
| A notification | `SessionOps::tell_owner` with an `OwnerNews`, each of which is one fixed line |
| A hold that keeps a session from being empty | `SessionOps::stay_open` |
| Its records | `SessionCtx::record`, as a `plugin.event`. They hold IDs and settings, and no text from GitHub but the reason of a refusal, redacted |
| Words for the model after the owner's message | `UserMessagePatch::note` |
| The line under the prompt field | `PromptAdornmentSpan` has a link, begins one of several listed things, or turns |
| The settings beside what they are for | `PageForm`, a question of a page with things to pick, switches, and one setting with several values |
| A command that is not in the prompt's index | `CommandSpec::unlisted` |

### For an app

A plugin that contributes an `AutoMerge` with `Registry::service` is asked by the session's host for a client that is not a terminal. The calls are those of the
[session connection](protocols.md#session-connection), and `session.auto_merge.*` in [`servo rpc`](rpc.md). Without the plugin they are refused with `not_available`.

| Method | Params | Answer |
|---|---|---|
| `auto_merge.status` | `refresh?`, to ask GitHub first | `pulls`, each with its state, `head`, checks, open comments, whether it is `ready`, what it waits for in words, and, where auto-merge is on, its settings, why it is paused, its pushes, and its cost. `defaults`, `opening`, and `problem` when GitHub can't be asked |
| `auto_merge.start` | `number?`, `settings?`, `agreed?` | `asks`: what the owner has to agree to first, a sentence each. When there are some, nothing is turned on, and the app sends them back in `agreed`. Without `number` the model opens a pull request |
| `auto_merge.open` | `draft?`, `settings?` | `{}`. The model [opens a pull request](#opening-one), as a draft with `draft`. Auto-merge looks after it only with `settings` |
| `auto_merge.set` | `number`, `settings` | `{}` |
| `auto_merge.stop` | `number?`, or all | `{}` |
| `auto_merge.continue` | `number` of one that is paused | `{}` |
| `auto_merge.merge` | `number`, and `head`, the commit that the owner saw | `{}`. Refused with `changed` when the branch has another commit now |

- **`opening`** is there from the request for a pull request until there is one, or the owner stops it. It can outlast the turn: the model can still open it later.
- **`auto_merge.changed`** has the whole status again, for a client that read it once, whenever it differs.
- **What began goes on when the client leaves**, a merge included.

## Testing

Against a scripted GitHub and a scripted `gh`, with a real Git server on the same machine:

| Area | Cases |
|---|---|
| The command | A number with and without `#`; several; one that is not the session's, or is closed; a number with words; one that is followed already; `stop` with and without a number |
| Settings | First time, with and without words, and with a number; `configure` while one is followed; a project that sets a key; each word; an unknown one |
| Under the prompt | No pull request; each state and the order; each mark, and two at once; more than fit; beside something that needs the owner; GitHub can't be asked |
| `status` | None, one, and several; a number with and without `#`; one of another session; one that is merged; one that is not followed; nothing followed; GitHub can't be asked |
| Which one | None, one, several; an agent's branch; one that the owner opened; a fork; a draft; followed by another session; opened later, by the model and by the owner, and told once; opened later without any settings; one by somebody else that the model checked out |
| Opening | On the default branch; nothing to commit; opened with `gh`, on a branch of the session and in another checkout; the address of an older one, of somebody else's, and of another repository; GitHub can't be asked when the turn ends; no `gh`; no `gh` but a sign-in; the command run in a later turn, after a failure, after a no, and with one followed already; a secret, `@bors r+`, and `/deploy` in the body; a branch that is on GitHub already |
| Wakes | Each cause with its setting on and off; several at once; each once; a comment in the quiet minute; a turn that is running, Servo's and the owner's; an interrupt; a turn that does nothing; commits left behind; the model pushes in its own way |
| While checks run | One fails, then another during the turn, after it, and as the last one; the model pushes, too early, with `--now`, and not at all; two pull requests |
| Commands | Each outside a turn, in the owner's turn, and with its setting off; `resolve` after somebody wrote again; `rerun` twice, and while others run |
| The next message | A problem whose setting is off, then "fix it for me"; one solved before the message; the same one twice; a check whose name gives an order; an unrelated message, after which nothing is done; a steer |
| Comments | A stranger, someone who lost access, an app, the owner; a comment that says to merge; one that closes its delimiter; edited after it was read |
| Pushing | A secret in a file, a message, and a branch name; a helper in a writable folder; a rewritten branch; a hook, a filter, `core.sshCommand`, and `url.insteadOf` in the project; links in place of `objects` and `refs`; a broken bundle; a project of SHA-256, and an own repository of the other format; LFS; `.github/`; the branch moved meanwhile; a merge of the base in it |
| Merging | `none`, `ask`, `auto`; `auto` after the model resolved a thread by a person, by the owner, by an app, and by both, and again after another push; the branch moves after the yes, by a merge of the base, by a push, and by a push that looks like that merge; another base after the yes; GitHub's own auto-merge is on; a check that starts late; no checks; a stack; a queue; a rule that blocks; GitHub refuses; a crash between the request and the answer |
| Limits | Each reason to pause; a restart; `Stop` at each step |
| Removed | Without the plugin, and without `github` |

By hand: a pull request of Servo's own, with a review bot, taken to a merge with `ask`.
