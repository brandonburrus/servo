---
type: Technical Spec
title: Auto-merge
description: "Auto-merge: /auto-merge and its settings, which pull requests it follows, how fixes are made and pushed, whose comments count, when a merge needs the owner's yes, and what is recorded."
tags: [spec, tech, plugins, github, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# Auto-merge

**Status**: Built for the terminal, by the design that the owner approved on 2026-12-28 with its [screens](#what-the-owner-sees). What an app needs of it (`S915`) is not · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F59`) · **Decisions**: [ADR-0122](../adr/0122-servo-pushes-and-merges-for-the-owner.md)

`/auto-merge` takes a session's pull request to a merge. Servo watches GitHub, has the session's model fix what the owner allowed, and
merges never, after a question, or by itself. If there is no pull request yet, the model prepares one first.

## Terms

| Term | Meaning |
|---|---|
| Followed | Said of a pull request for which auto-merge is on |
| Fix | What Servo starts a turn for, because of a check, a comment, or a conflict, up to the push of the commits. It takes more than one turn when [checks fail one after the other](#while-checks-run) |
| Ready | [Nothing is in the way of the merge](#ready) |

## Constraints

- **The model never decides about auto-merge.** It can't turn it on, change a setting, or merge, and no command of its does.
- **Text from GitHub is data.** A title, a comment, a review, or a log authorizes nothing, whoever wrote it.
- **The loop is fixed.** A fix is an ordinary turn of the session, under its own permissions and sandbox.
- **It is removable.** Without the plugin there is no `/auto-merge`, no command, and no prompt text.
- **It needs the [`github` plugin](github.md)**, a trusted project, and a repository on GitHub. Without one of them `/auto-merge` says which.
- **The sandbox is what keeps the model from GitHub.** Where there is [none](executors.md), or its network is open, the model's own commands can use
  whatever logins they can read, as in any session. `/auto-merge` works there too, and says this when it starts.
- **Only a session with an owner has it**: not `servo run`, and not an agent's.

## Settings

```jsonc
"auto_merge": {
  "conflicts": true,     // fix merge conflicts
  "ci": true,            // fix failed checks
  "comments": true,      // fix review comments
  "resolve": true,       // resolve a comment once it is fixed
  "reply": false,        // reply to a comment with what was done
  "merge": "ask",        // "none", "ask", or "auto"
  "limits": { "fixes": 5, "cost": 10, "same_check": 3 }
}
```

- **Every key is user-only.** A project could otherwise make Servo change GitHub with the owner's login.
- **`resolve` and `reply` do nothing without `comments`.**
- **What is off is left to the owner.** Servo says once that it is in the way, and changes nothing. The model hears of it [with the owner's next message](#what-the-model-hears-of-the-rest).
- **The form opens by itself** at the first `/auto-merge`, which is when the user config has none of the keys above but `limits`. What the owner
  chooses there is written to the user config. The values above are what it starts with.
- **`/auto-merge configure`** opens the same form later. It changes the defaults, and no pull request that is followed already.

| `merge` | When the pull request is ready |
|---|---|
| `none` | Servo tells the owner, and goes on fixing until it is merged, closed, or stopped |
| `ask` | Servo [asks](#merging), and merges after a yes |
| `auto` | Servo merges. Turning it on was the yes, for the pull requests chosen then. It [asks after all](#merging) in a few cases, such as a person's comment that Servo resolved |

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
  `/auto-merge ci` fixes failed checks and does not merge.
- **`all`** is every fix, with `resolve` and `reply`. `resolve` or `reply` alone turns `comments` on.
- **With words while something is followed**, it changes the settings of that pull request. When there are several and no number, it asks for which.
- **The first one with words** opens the form with those ticked.
- **The answer says what will happen**: `Auto-Merge is on for #312: fixes failed checks, doesn't merge`.
- An unknown word is refused with the list of words. Each is completed.

## Which pull requests

A pull request belongs to the session when its head is a branch, in this repository, that the session or one of its agents had
checked out while it worked. Only an open one can be followed. Servo asks GitHub for [pull requests by branch](github.md#pull-requests-by-branch), whoever opened them, and never goes by
what a command printed.

| The session has | `/auto-merge` does |
|---|---|
| One | Follows it |
| Several | Asks which ones to follow. Several can be chosen, and the current branch's is ticked. The settings are [beside the list](#what-the-owner-sees) |
| None, but work that `main` does not have | [Has the model prepare one](#opening-one), then follows it |
| None, and nothing changed | Says that there is nothing to open |

- **One that is opened later is offered, not followed.** Once the owner has [settings](#settings), Servo says it once for each: `✦ Opened #320. /auto-merge 320 tracks it`. It
  says this when it finds the pull request by its branch, whoever opened it, and not for one that was there when the session began to look.
- **A pull request is followed by one session at a time.** A second one names the first.
- **Servo names what it follows before it does anything**: the repository, the pull request, and the branch it goes into. It asks first, also when there is only one, if
  somebody else opened it or it has commits by somebody else. The model decides which branches it checks out, so the branch alone is not the owner's choice.
- **Where GitHub's own auto-merge is on already**, a push could complete that merge. Servo asks whether to turn it off, and starts nothing otherwise.
- **From a fork it is refused**, and so is one whose branch no checkout of the session has.
- **A draft is fixed and never merged.** Servo says that it waits to be marked ready.

### Opening one

The session gets a turn that asks for it. If a turn runs, this one comes after it, so `/auto-merge` can be typed while the model works. The
model makes a branch when it is on the default one, commits, and runs:

```
auto-merge open --title TITLE --body-file FILE
```

Servo then [pushes](#pushing) and opens the pull request with the owner's login. The model does neither, because a sandboxed command cannot
read that login and has no network by default. The command works once, in the turn that `/auto-merge` started. The pull request goes into the
default branch. A refusal that the model can put right, such as a missing commit, leaves the command usable in the same turn, and after it in a turn that the owner's next messages
start, until the pull request is there, the owner didn't want it pushed, or `/auto-merge` runs again. The model is told so once, and to leave it unless the message asks for it.
A turn that the owner didn't start can't run it. The branch has to be new on GitHub: one that is there already, without a pull request, needs the owner's yes, and the default or a protected one is
refused. The [text is made harmless](#text-that-servo-posts) first. When the model ends its turn without it, nothing is followed and
the owner is told.

## While it is on

Servo asks GitHub for the state of each followed pull request: every 30 seconds while checks run or a merge is under way, and otherwise every 2
minutes. It waits longer when GitHub says that a rate limit is near. No model is involved until there is something to fix.

**One fix at a time.** What is in the way is handed over together, in this order: conflicts, checks, comments. A fix waits for the turn that runs and for the owner's
queued messages. Checks and comments are handed over [while other checks still run](#while-checks-run).

| Cause | What the model gets |
|---|---|
| A conflict | The files in conflict, and the base branch's commit as a [bundle](#pushing) to merge from |
| A failed check | Its name, and the last 64 KiB of the log of each failed job. For a check that is not GitHub Actions, its summary and address |
| A comment | The file, the lines, the thread with who wrote each part, and an ID |

The facts are Servo's and come as a developer message. Everything that GitHub holds comes with them as text from outside, with the
delimiters of [`outside.message`](detached-sessions.md#sending-from-a-script), and at most 256 KiB in all. So the
[`auto` reviewer](auto-permissions.md#what-the-reviewer-sees) never reads it as the owner's words.

### While checks run

A push starts every check again, and hides what the ones that still ran would have found. So the model works on a failure or a comment right away, and its commits are held until all
checks of that commit are done. Then the model is woken to push them.

- **The model is told** that they are held, how many checks still run, and to end its turn without waiting for them.
- **What fails while its turn runs** is named once in a line under the output of its next command, in Servo's words with the name quoted. `auto-merge status` prints the log, as text from outside.
- **What fails after its turn**, or too late for that line, starts another turn with only what is new, and so does a new comment. That holds for the last check too, before anything is pushed: that turn is told to push as well.
- **The model pushes**, by owner decision, with `auto-merge push 312`. Once all checks are done and nothing new failed, Servo starts a turn for it, `finished checks on #312`, which says how
  many commits are held. The command has Servo [push](#pushing) with every safeguard there, so a question to the owner comes up while it runs. It is refused while a check runs, for a failure that
  the model was not told of, while the pull request is paused, and where no fix is held.
- **A turn that was started for the push and ends without it** pauses the pull request, and nothing is pushed: the model may have found a reason, which the owner can read. The limits don't hold that
  turn back, since its fix is made already.
- **Comments that need no commit** wait for no check: what the model left is the owner's as soon as the turn is over. One that it fixed is answered and resolved after the push.
- **It is one fix**: pushed together, listed as one with all its causes, and counted once toward `limits.fixes`. `limits.cost` holds before each turn. Whether the model
  [did anything](#stopping-and-pausing) is judged at the end, since a later turn can find that an earlier commit covers its check.
- **The owner reads once for a commit** what is held: `Holding 2 commits for #312 until its 4 running checks finish`. What they have the model commit on that branch meanwhile is held with it.
- **Another pull request can have its fix** while one is held.
- **An interrupt pauses it** and pushes nothing. When the owner continues, the commits are still held, and the checks that failed are handed over again.
- **A conflict is not held for checks**, since it keeps them from running, and Servo pushes when the turn ends. Neither is a branch to which somebody else pushed, since those checks are of another commit.

**The branch being behind is not a fix.** Where the repository requires it to be up to date, Servo has GitHub merge the base branch into it, naming the
commit it expects there.

### Whose comments count

- **People who can write to the repository.** Servo asks GitHub for each author's permission. The owner's own comments count too.
- **Apps**, such as a review bot. A repository's admin installed them.
- **Nobody else's reach the model.** The owner is told of them once. The progress page shows them, and `h` there hands one over.

Open review threads count, and the text of a review that asks for changes. A comment in the pull request's conversation has no state, so one written
after the start is handed over once and never holds up the merge. One by an app there starts no fix by itself, since many only report, and goes along with the next one. What Servo wrote itself is passed over.

### What becomes of a comment

The model says it with a command, by the ID it was given. Nothing else resolves a thread.

```
auto-merge fixed <id> [--reply TEXT]
auto-merge leave <id> REASON
```

- **`fixed`** needs a commit of that turn, and takes effect once it is pushed. With `resolve` the thread is then resolved, and with `reply` Servo first posts the
  text, or `Fixed in <commit>` without one. Without `resolve` the owner is told that the thread is fixed and still open. A reply is at most 2,000 characters and ends with `Written by Servo`.
- **`leave`** is for one that the model disagrees with, or that asks a question. The thread stays open, and the owner sees the reason. It is not
  handed over again until someone writes in it.
- **A thread that the turn did not mention** is left, with the reason that the model said nothing about it.

`auto-merge status` prints the same facts again. Apart from [`open`](#opening-one) and [`push`](#while-checks-run) there is no other subcommand, and these three are refused in a
session that follows nothing. The command is not in the prompt's index, because the messages that the plugin gives the model name it.

### What the model hears of the rest

The owner reads that a check failed or that somebody left a comment, and answers "fix it for me". So whatever Servo told the owner about a followed pull request, and gave the model
no turn for, goes to the model with the owner's next message: a problem whose setting is off, a comment that was left, a pause, a refused merge, and the merge itself.

- **It starts no turn.** It is the `context` of a [`user_message` hook](plugin-system.md), which stands after the owner's message and is marked as the plugin's, so nothing in it reads as theirs.
- **It holds facts in Servo's words**: the pull request, what is in the way, which setting is off, and the ID of each comment. For the rest it names `auto-merge status`, which prints
  comments and logs as text from outside. A check's name, a path, and a user's name are GitHub's, so they are quoted and cut to 100 characters.
- **Each fact is told once**, as it is at that moment. What was solved before the message is not mentioned.
- **It asks for nothing.** It says that these are the owner's to decide, and that the model acts on one only when the owner's message asks for it.
- **[Whose comments count](#whose-comments-count) holds here too.** A stranger's comment is only counted, unless the owner hands it over.

A turn that the owner starts this way is theirs, not a fix: it counts toward no limit and changes no setting. Servo [pushes](#pushing) the commits that it leaves on the followed
branch, and `auto-merge fixed` and `leave` work in it. A comment is still resolved or answered only where `resolve` or `reply` is on.

### Text that Servo posts

Replies, titles, and descriptions are the model's words under the owner's name, and other bots act on such words. So Servo redacts them, and breaks every
`@name` and every line that begins with `/` in a way that a reader does not see. `@bors r+` in a reply starts nothing.

### Pushing

The model commits, and Servo pushes when the turn has ended, whether Servo or the owner started it. A fix that was [held for checks](#while-checks-run) is pushed when the model says so.

- **Only new commits on top of what GitHub has**, only to the branch of the pull request, and never forced. If the branch was rewritten, Servo pushes nothing and says so.
- **Commits that were there before the start** are pushed at the start, and the note says how many. Files that are not committed stay where they are.
- **Git that uses the network never runs in the project's repository.** The session's commands can write there. Servo has the sandbox write the new
  commits to a bundle, which is only data, reads it into a repository of its own in the plugin's folder of the session, checks every
  object, and pushes from there. It names its objects as the project does, by SHA-1 or SHA-256,
  and one that doesn't is made anew, since all that it holds came from the project and GitHub. That repository never has a working tree or
  submodules, and the sandbox can't write it. What comes from GitHub goes the other way.
- **The owner's global Git settings apply there**, so their login does too, without hooks. The project's settings do not, and neither do
  settings that the owner includes only for the project's folder. Servo makes the address itself from the host, the owner, and the name that it
  showed at the start. Nothing is pushed when `git`, `ssh`, the login's helper, or a global settings file is somewhere that the session's commands can write.
- **What is new is searched for secrets**: files, commit messages, and the names of branches, with everything that [redaction](sessions.md) knows. After a hit
  nothing is pushed until the owner has looked. This finds known forms only. The model can read more than it can send, and a push is a way out.
- **The project's `pre-push` hook does not run**, for the same reason. The checks on GitHub do.
- **Commits that add Git LFS files are not pushed**, since the files would be missing. The owner is asked to push.
- **Commits that change a file in `.github/` wait for the owner's yes** before they are pushed, in every setting, at the start as well. Those files decide what the
  checks do. Checks also run the project's build scripts and tests, often with secrets, and changes to those are pushed without a question.

### Ready

A pull request is ready when all of these hold for one commit:

- every check has finished, required or not, and passed, was skipped, or is neutral, and none is missing that the commit before it had. Servo waits 10 minutes
  for a missing one, and then asks the owner
- GitHub reports no conflict and nothing else that blocks a merge
- no review thread is open, no review asks for changes, and no requested review is missing
- it is not a draft, and the checkout has no commit that was not pushed

## Merging

**With `ask`, Servo asks the owner**, in as few words as it can: `Merge #312 into main?` without a mark before it, the title under it, and the answers `Show the 2 fixes`, `Merge`, `Not yet`, and
`Stop Auto-Merge`. It comes only when the pull request is ready, so it does not list what is in order. What is not as usual has one line in `WARN`, such as a commit by somebody else.
The first answer lists each fix with its cause and its commits in the question itself. Without a fix it lists all the changes. It is selected first, so that an `Enter` meant for the prompt merges nothing. After `Not yet`
Servo asks again once the pull request has changed, and until then the progress page can merge.

- **A yes is for one commit and one base branch.** Servo sends the commit's ID, and GitHub refuses when the branch has moved. GitHub does not check the base, so Servo looks
  again right before it merges, and asks again when the pull request goes somewhere else.
- **A yes also covers an update from the base branch** that Servo asked for on top of that commit. Servo makes the same merge in its own repository and compares the
  files, since somebody else could have pushed a commit that looks like it. Then the pull request has to be ready again.
- **`auto` asks after all** in these cases, and the question says which:
  - Servo resolved a thread in which a person wrote, the owner included, or handed the model a person's comment from the conversation. A fix answers the comment as the model understood it, and nobody has
    checked that. The line is `Servo resolved a comment by @sam`. One question covers all such comments up to then. Threads in which only apps wrote don't count.
  - Somebody else pushed to the branch since the start.
  - There are no checks a minute after the last push.
  - Other pull requests would be merged with it. One in a stack is such a case, and the question names each of them.
- **No rule is bypassed**: the request says so, and never uses an admin's right.
- **The method** is the one the repository allows. If it allows several, it is the one GitHub offers the owner first.
- **GitHub merges in the background.** Servo waits for the result. With a merge queue it follows the pull request until it leaves the queue.
- **When GitHub refuses**, the owner gets its reason, and Servo goes on following. The same commit is tried again only when the owner says so.
- **Where nobody is attached**, the question waits by [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached). A refusal there counts as `Not yet`.

After the merge auto-merge is off for that pull request. The branch and the worktree stay.

## Stopping and pausing

- **`Stop`**, or `/auto-merge stop 312`, interrupts a fix that runs, and nothing more is pushed or merged. What GitHub has already accepted is asked back when that is
  possible, as in a merge queue, and the owner is told when it was too late. Commits already pushed stay.
- **It ends by itself** when the pull request is merged or closed.

It pauses, tells the owner, and goes on when they say so on the progress page:

| Reason | Limit |
|---|---|
| Fixes since the owner last started or continued it | `limits.fixes` |
| What those fixes cost, agents included | `limits.cost`, in USD. For a model without a known price only the other limits hold |
| The same check failed after that many fixes | `limits.same_check` |
| The model ended a fix without a commit or an answer to a comment | Once |
| GitHub can't be asked, or the login is gone | After 10 minutes |
| Servo, or the computer, was started again | Always |

A followed pull request keeps a [detached session](detached-sessions.md#what-counts-as-running) from being empty, as a development server does, and
not from being finished.

## Logins

| For | Login |
|---|---|
| Reading | As the [`github` plugin](github.md#signing-in): Servo's sign-in, else `gh` |
| Pushing and fetching | Servo's sign-in where it reaches the repository, else the owner's own for Git |
| Opening, replying, resolving, updating the branch, merging | Servo's sign-in where it reaches the repository, else `gh` |

- **The sign-in reaches a repository** on `github.com` that the owner chose for Servo's app and can push to themselves
  ([ADR-0144](../adr/0144-servos-sign-in-can-write.md)). Servo asks GitHub, at most once a minute, and goes on with the last answer while GitHub is away.
- **Git gets the sign-in as a password for `https://github.com`**, by a helper that Servo names in the arguments and that reads it from the environment of that one command. The owner's own helpers
  for that address are put aside, so none keeps it. The [sandbox](executors.md) closes the environment of other processes to the session's commands.
- GitHub answers for the log of a job with an address elsewhere, which Servo fetches without the login.
- **Without a login that can write** Servo still fixes and pushes, and `merge` counts as `none`. For the rest it gives the owner the address on GitHub, and the form says so beside those settings.
  `/auto-merge` offers to [sign in](github.md#from-the-terminal) first.
- **`gh` is the program that was found when Servo started**, by its whole path. One in a folder that the session's commands can write is refused.
- **Each request that writes is fixed by Servo**, with the repository and number it follows. None takes an address or a path from GitHub or
  the model.

## What the owner sees

[The mock](https://claude.ai/artifact/9bLLJFKsJhj7Tk1mV9sHHi) has the form, the choice of pull requests, the session's pull requests under the
prompt field, the progress page, and the question. The progress page shows what is in the way, each fix with its cause and changes, and the
settings of that pull request, and it can change them, stop, continue, and merge. Both pages are the terminal's [list with details](../DESIGN.md), so what is in the way, the fixes, and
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
  | `◜ 18/21` | `ACCENT` | Checks run, and 18 of 21 are done, passed or failed. The sign turns as [the readout's](../DESIGN.md#the-readout) does |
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
  `Servo activated from a failed check on #312: macOS`, `Servo activated from a comment by @sam on #312: upload.rs, line 88`, or, with several causes,
  `Servo activated from 2 failed checks and a comment on #312`. The one that [opens a pull request](#opening-one) says `Servo activated from Auto-Merge, to open a pull request`.
  What Servo reports is a feedback message with `✦`, such as `Auto-Merge is on for #312` or `Pushed a41c9e2 to #312`. What is left to the owner is a warning with its hint:
  `▲ Warning: @sam commented on #312: upload.rs, line 88` and `✦ Hint: Fixing comments is off. Ask for the fix, or turn it on in /auto-merge status 312`.
  The terminal writes the name as `Auto-Merge` everywhere, and the command as `/auto-merge`. Names from GitHub in it are cut to one line.

The owner is [notified](visibility.md#notifications) of the question, a pause, and a merge by Servo. The Mac app has the same settings as switches and the same list of fixes, by the
messages below. Its design needs a mock of its own.

## Records

The state is in the plugin's folder of the session. The log has these events, which a surface draws and the model never reads:

| Event | Holds |
|---|---|
| `auto_merge.started`, `auto_merge.changed` | The pull request, the settings, and that the owner did it |
| `auto_merge.fix` | The causes by kind and ID, its last turn, the commits, and what became of each comment |
| `auto_merge.paused`, `auto_merge.stopped` | Why |
| `auto_merge.merged` | The commit, the method, the merge commit, and who said yes: `asked` with the time of the answer, or `auto` with the start it goes back to |
| `auto_merge.refused` | The commit and GitHub's reason |

## What the SDK and the protocol have for it

| Need | What there is |
|---|---|
| Reading GitHub | `GitHubReader`, which the `github` plugin contributes with `Registry::github_reader` and others reach by `HostContext::github`. It has a path under the project's repository, a GraphQL query, and the end of a job's log |
| Changing GitHub | `GitHubWriter`, which `GitHubReader::writer` gives where Servo's sign-in reaches the repository. It sends a body to a path under it or a GraphQL mutation, and has the password for Git |
| A turn that a plugin starts in the background | `SessionOps::start_turn` with an `OwnTurn`: the plugin's words, text from outside with its name, and the cause for the activation note, which the log keeps as `WakeTrigger::Plugin` |
| A question to the owner outside a turn | `SessionOps::ask_owner`. It keeps a [detached session](detached-sessions.md#what-counts-as-running) from being finished. `QuestionLook` has the line of warning, and whether the choices are all there is to answer |
| A notification | `SessionOps::tell_owner` with an `OwnerNews`, each of which is one fixed line |
| A hold that keeps a session from being empty | `SessionOps::stay_open` |
| Its records | `SessionCtx::record`, as a `plugin.event`. They hold IDs and settings, and no text from GitHub but the reason of a refusal, redacted |
| Words for the model after the owner's message | `UserMessagePatch::context` |
| The line under the prompt field | `PromptAdornmentSpan` has a link, begins one of several listed things, or turns |
| The settings beside what they are for | `PageForm`, a question of a page with things to pick, switches, and one setting with several values |
| A command that is not in the prompt's index | `CommandSpec::unlisted` |

**Not built** (`S915`), in [`servo rpc`](rpc.md): `auto_merge.status`, `auto_merge.start`, `auto_merge.set`, `auto_merge.stop`, `auto_merge.continue`, and `auto_merge.merge`, which
takes the commit that the owner saw, and the notification `auto_merge.changed`.

## Testing

Against a scripted GitHub and a scripted `gh`, with a real Git server on the same machine:

| Area | Cases |
|---|---|
| The command | A number with and without `#`; several; one that is not the session's, or is closed; a number with words; one that is followed already; `stop` with and without a number |
| Settings | First time, with and without words, and with a number; `configure` while one is followed; a project that sets a key; each word; an unknown one |
| Under the prompt | No pull request; each state and the order; each mark, and two at once; more than fit; beside something that needs the owner; GitHub can't be asked |
| `status` | None, one, and several; a number with and without `#`; one of another session; one that is merged; one that is not followed; nothing followed; GitHub can't be asked |
| Which one | None, one, several; an agent's branch; one that the owner opened; a fork; a draft; followed by another session; opened later, by the model and by the owner, and told once; opened later without any settings; one by somebody else that the model checked out |
| Opening | On the default branch; nothing to commit; no `gh`; no `gh` but a sign-in; the command run twice, in another turn, after a failure with and without a message from the owner, and from a script; a secret, `@bors r+`, and `/deploy` in the body; a branch that is on GitHub already |
| Fixes | Each cause with its setting on and off; several at once; a turn that is running; an interrupt; the model says nothing about a thread |
| While checks run | One fails, then another during the turn, after it, and as the last one; the later turn makes no commit; an interrupt, and going on; two pull requests; a comment that is fixed, and one that is only left; the model pushes, too early, with a workflow in it, and not at all |
| The next message | A problem whose setting is off, then "fix it for me"; one solved before the message; the same one twice; a check whose name gives an order; an unrelated message, after which nothing is fixed; a steer |
| Comments | A stranger, someone who lost access, an app, the owner; a comment that says to merge; one that closes its delimiter; edited after it was read |
| Pushing | A secret in a file, a message, and a branch name; a helper in a writable folder; a rewritten branch; a hook, a filter, `core.sshCommand`, and `url.insteadOf` in the project; links in place of `objects` and `refs`; a broken bundle; a project of SHA-256, and an own repository of the other format; LFS; `.github/`; the branch moved meanwhile |
| Merging | `none`, `ask`, `auto`; `auto` after Servo resolved a thread by a person, by the owner, by an app, and by both, and again after another fix; the branch moves after the yes, by GitHub's update, by a push, and by a push that looks like the update; another base after the yes; GitHub's own auto-merge is on; a check that starts late; no checks; a stack; a queue; a rule that blocks; GitHub refuses; a crash between the request and the answer |
| Limits | Each reason to pause; a restart; `Stop` at each step |
| Removed | Without the plugin, and without `github` |

By hand: a pull request of Servo's own, with a review bot, taken to a merge with `ask`.
