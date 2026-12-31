---
type: Technical Spec
title: Session library
description: "The ways to find, export, archive, and delete sessions: one search over everything said, prompt recall, Markdown and JSON export, and deletion that never loses a worktree."
tags: [spec, tech, sessions, tui]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Session library

**Status**: Approved by the owner on 2026-12-22 · Built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F23`) · **Decisions**: [ADR-0061](../adr/0061-storage-is-trimmed-before-sessions.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

Sessions pile up. A person can find one by what was said in it, write one to a file, hide it, and
delete it. Limits on space are in [storage](storage.md).

The owner approved the commands, flags, and keys below.

## Commands

```
servo session search <text> [--here] [--since DATE] [--limit N] [--json]
servo session export <id> [--out FILE] [--json] [--thinking]
servo session archive <id>...
servo session unarchive <id>...
servo session rm <id>... [--yes]
```

`/sessions search|export|archive|unarchive|rm` does the same in the terminal, beside `/sessions keep`,
and so does the list that `Ctrl+K` opens in `/sessions`.
`remove` and `delete` also mean `rm`, as everywhere. From a `bash` call all of them are refused. Letting
the model read earlier sessions is [out of scope](#out-of-scope).

**A session and its agents are one unit.** Archiving or deleting it takes them along. Neither
works on one agent alone, and the message names its parent.

## Finding a session

**[`/sessions`](sessions-screen.md) is the one place to look.** `/` begins a search there:

```
╭ Sessions ────────────────────────────────────────────────────────────────╮
│                                                                          │
│ token bucket                                               Every project │
│                                                                          │
│ Titles                                                                   │
│ ◜ Token bucket limiter                                               12m │
│                                                                          │
│ In conversations                                                         │
│   Fix flaky login test                                            Dec 19 │
│   Swap the token bucket for a sliding window                     +2 more │
│   Billing spike            ~/billing                               Nov 3 │
│   $ rg "token bucket" src/                                               │
│                                                                          │
╰──────────────────────────────────────────────────────────────────────────╯
 ~/api   Enter Open  → Preview  Tab This project  Ctrl+K More  Esc Clear
```

- **Titles match at once**, and the conversations follow as they are found, in one group each. A
  session whose title matches is only in the first. `/sessions search <text>`
  opens the same screen with the text filled in.
- **A search covers every project**, whatever the list shows. `Tab` narrows it to this one, and the
  field says which it is. Words that match are highlighted.
- **`→` shows what is around the match** in the [preview](sessions-screen.md#preview), and `Enter` opens
  the session there too.
- **The host is asked 80 ms after the last key.** Until it answers, what it found before stays for as
  long as it still matches.
- **What is searched**: titles, what the owner typed, the model's replies, and commands with their
  descriptions, in every project. Command output and thinking are not, since they are long and mostly
  noise, and neither are the contents of files, skills, and references that a prompt brought in. `user.message`
  [records the typed text by itself](auto-permissions.md#what-the-reviewer-sees) for this. In older
  logs, the blocks that a mention, a reference, or a skill added are left out by their markers.
- **`--here`** is this repository with its worktrees, or this folder outside Git, which is also what comes
  first without it. `--since` goes by the UTC day on which something was said, and for a title by when
  the session was last used.
- **How it matches**: every word has to be in the same message, in any order and also inside a longer
  word, ignoring case in every language. `"two words"` keeps words together, across a line break too,
  and `\"` is a quote mark. There are no patterns.
- **Order**: sessions of this project first, then the most recently used. Each shows up to three
  matching lines, and the list at most 50 sessions, or `--limit`.
- **A fork repeats nothing.** It holds a copy of its source's messages, and those count only when the
  source is gone.
- **`Enter` opens the session at the match.** A running one is joined, and a match in an agent
  opens the agent's page. In the session that is open already, the view goes there. Pages of the
  conversation load until the match is there, and whoever scrolls first is left where they are.
- Archived sessions are found too, and marked, once there are any.
- **A surface asks `SessionLibrary::search`**, a stream that gives each session as it is found and what
  could not be read at the end. Dropping it ends the search. `SessionLibrary::around` gives the
  part of a stored log around one event, at most about 4,000 of them.
- **What is shown is redacted again** and has control characters removed, as is everything exported.
  Servo uses the secrets it can know without unlocking the keychain: variables, patterns, and any it
  has already read.
- `--json` prints one object for each match, and not only for the newest three of a session: `session_id`, `agent_id` when an
  agent said it, `title`, `cwd`, `state`, `kind` (`title`, `prompt`, `reply`, or `command`), `seq`, `at`, and
  `line`. Finding nothing is not an error.

**There is no index.** A search reads the logs, so nothing can be out of date and nothing more is
stored. In two trials on about 1 GB of made-up logs, a scan took 0.1 to 0.5 seconds with every
core and up to 3 with one, with the files already in memory. Logs are read with the SDK's
`visit_committed`, which gives one line at a time and refuses links and logs from a newer Servo.
Lines are checked as bytes first, for the words as they are written in JSON, and only those that
can match are read as events. Some lines are read whatever their bytes are, because the bytes differ
where the letters match: a line that holds one of the 19 characters outside ASCII that match plain
letters when case is ignored (such as the Kelvin sign for `k`, or `ß` for `ss`), an escaped control
character, or a skill's text. A word with letters outside ASCII is not checked as bytes either. A search
never loads a whole log into memory, and a new letter cancels the one before.

### Recalling a prompt

`Ctrl+R` in the prompt field searches the prompts typed before, in every session, newest first.

```
╭─ Your earlier prompts ───────────────────────────────────────────────────╮
│ Why does the login page flash?                                           │
│ Review the diff                                                          │
│ Look at the error paths first.                                           │
│ Make the login test steady                                               │
├──────────────────────────────────────────────────────────────────────────┤
│ Search                                                                   │
╰──────────────────────────────────────────────────────────────────────────╯
 4 found                             Ctrl+R Older  Enter Put in prompt  Esc Close
```

- **The selected prompt shows all of its lines**, as far as ten fit, and any other its first one with
  `+N lines`. `Ctrl+R` again goes to an older one.
- **`Enter` puts one in the field to edit.** It is never sent by that key. `Down` then brings back
  what was being typed, and the status row says so. `Esc` leaves the draft as it was.
- **A question that needs an answer** is in front of the list, which is there again after it.
- With [vim editing](vim-editing.md), the key is redo in NORMAL and opens the list in INSERT.
- The action is `prompt.search_prompts` in the keybinds file.

The up and down keys work as before, and so do the limits of 1,000 prompts and 256 KiB. The file keeps its form, so an older Servo can share it.

## Exporting

**Markdown** is for reading and sharing:

- The title, dates, model, and number of turns, then each message in order.
- What the owner typed, and the names of files, skills, and references that came with it, without their contents.
- Each command with its description, the command, and the output as the model saw it, already
  shortened. A refused command and an interrupted reply say so, and so does the place where the
  conversation was compacted or forked. Agents' answers appear where the model read them.
- Thinking only with `--thinking`. The home folder is written as `~`.
- **Text cannot pose as something else.** A code fence is longer than any inside it, and a heading
  within a message is escaped, so output that looks like a turn does not read as one.

**`--json`** is the session's log, event by event, in Servo's
[event schema](protocols.md#event-schema). Its first event gives the schema version. Thinking is in it,
and so is the text of files and skills that a prompt brought in. Attached files, saved outputs, and
the logs of its agents are not. An agent's session can be exported by
its own ID.

- `servo session export` writes to standard output, or to `--out`. `/sessions export [file]` writes to
  `exports/` in Servo's home, readable only by the owner, and prints the path. It does not write to the
  project, where the next snapshot or commit would pick it up. Neither overwrites a file.
- `/sessions export` takes `--json` and `--thinking` too, and the list of `Ctrl+K` writes Markdown. Without a
  name, the file is called after the title, and a number is added when that name is taken.
- A running session is exported up to its last recorded event. The source is never changed.
- **Secrets Servo knows are removed**, as they are from the log. The output says that others may
  still be in it.

## Archiving

An archived session is hidden from `servo session ls` and from `/sessions` until something is typed.
`servo session resume` and `servo run --resume` pass over it when they are given no ID. `servo
session ls --archived` lists them.

- Nothing is deleted. [Trimming](storage.md#when-it-happens) treats it like any other.
- **Using it brings it back.** `storage.json` holds the time it was archived, and it is hidden only
  while its log has nothing later. So an older Servo that opens one brings it back too.
- A running session cannot be archived, so `/sessions archive` names another one than it is typed in.
- `SessionLibrary::stored` tells of archived sessions and says which they are. A surface leaves them out.

## Deleting

```
Delete "Rate limiter for the API"?

  41 messages, 3 agents, 12 MiB, last used 2 days ago. Its cost stays in servo usage.
  Stays: its worktree, with uncommitted work   ~/.servo/worktrees/api/rate-limiter
  Stays: the branch agents/parser, not merged

 > No
   Yes, delete it for good
```

**It is gone at once**, and cannot be brought back. "No" is selected first.

| Goes | Stays, and is named |
|---|---|
| The session and its agents' sessions, with everything stored in them | Forks of it, which are copies |
| Its prompts in prompt recall, found by their text in its log | A worktree with unmerged or uncommitted work, with an ignored file such as `.env`, that another session works in, or that Servo did not make. A folder that is ignored as a whole, such as `target/`, does not keep it |
| Servo's own refs for it, under `refs/servo/forks/` and `refs/servo/agents/` | Branches that are not merged, its agents' included |
| An empty worktree that Servo made, with its trust entry | |

- **Its cost stays in `servo usage`**: [what it used is kept](usage-records.md#usage-that-outlives-its-session), and none of what was said.
- **The starting point of a fork or an agent can be the only copy of uncommitted work.** It is one when
  no branch, tag, or other ref outside the session's own contains it. The box then says so in its first line.
  A repository that cannot be read counts as that case.
- **A running session is refused.** The message names `servo session stop`, or the process when it is a
  plain `servo run` or an older Servo. The session that is open cannot delete itself.
- **A session kept with `/sessions keep`** can be deleted, and the first line of the box says that it is
  kept. `keep` protects it from [trimming](storage.md), not from its owner.
- **`--yes` skips the question** for scripts. It refuses a session that is kept, and one whose deletion
  would lose the only copy of some work.
- Several IDs are shown and confirmed together.

- **In `/sessions`**, `x` deletes, and so does `Delete` in the list of `Ctrl+K`, which works in a search too.
  When nothing stays, the session is not kept, and no work is lost with it, the question is one line under
  the list: `Enter` deletes and `Esc` keeps. Otherwise it is the box above. `/sessions rm [title]` always asks in
  the box, because the cursor is on another session.
- **`x` never answers its own question**, because a terminal can send a held key as presses, and one held key
  would go through the list.
- **A session leaves the list as soon as its deletion is agreed to**, and the cursor is on the next one. It
  comes back, with the reason, when it could not be deleted.
- Keeping, exporting, and archiving have no key until the owner binds one.
- **It is refused when anything changed since the question**, so nobody agrees to what they did not see.
- **The `worktree_remove` hooks are asked before a worktree goes** ([outside a session](plugin-system.md)). One that blocks keeps
  the worktree for good: the session is still deleted, and `servo session rm` and `/sessions` name the worktree and the reason. Deleting [for space](storage.md) asks nobody, so a worktree stays there while such a hook is configured.

**A crash cannot leave half a session in the lists.** With every lock of the unit held, Servo first
writes down all that will go: the IDs, refs, worktree, and prompts. From then on no list shows any of
it, and the next start of Servo finishes what was not done. The folders go in the
[same way](storage.md#how-it-stays-safe) as when trimming deletes a session.

## Failure modes

| Failure | What happens |
|---|---|
| A log cannot be read during a search | It is skipped, and named after the results |
| A session is deleted while a search runs | It is left out |
| A log from a newer Servo | It is not searched, and named after the results |
| The export's file exists, or cannot be written | Nothing is written, and the message names it |
| Part of a deletion fails | The session is gone from every list. What is left is tried again at the next start, and named |
| The folder of a found session is gone | It is [refused, and named](starting-sessions.md#when-the-folder-is-gone) |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Titles filtered, 5,000 sessions | At most 50 ms for each letter | In-process test |
| First result of a search in 1 GB of logs, files in memory, every core | At most 300 ms | Criterion bench `sessions/1gb_search_first` |
| All results of the same | At most 1 s | Criterion bench `sessions/1gb_search_all` |
| Memory added by a search | At most 20 MB | Criterion bench |

From a disk that has not been read yet, a search is as fast as the disk. That was not measured.

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F23`.

| Area | Cases |
|---|---|
| Search | A title, a prompt, a reply, and a command; not output, thinking, a mentioned file, or a referenced issue or PR; several words, quotes, a quote mark, a backslash, a line break, and capital letters outside ASCII; plain letters that find the Kelvin sign and `ß`; this folder first; a fork beside its source and without it; an archived, a running, and an agent's session; opens at the match; a broken log; a secret in a result; each flag |
| Recall | From another session; edited and not sent; a deleted session's prompts are gone; an older Servo reads the file |
| Export | Markdown with a fence and a heading inside output, a refused command, an agent, a mention, a reference, and an attachment; `--thinking`; `--json` read back; a secret learned later; a file that exists; a running session |
| Archive | Hidden and found; brought back by use, also in an older Servo; passed over without an ID; its agents; refused while running |
| Delete | Yes and no; one agent alone; each reason a worktree stays; an unmerged branch; a fork's and an agent's only copy, with `--yes` too, and with the repository gone; running, in each way; several; a crash after each step |
| Refused | Each command from a `bash` call |

## Decisions

| Decision | Why |
|---|---|
| One list for titles and conversations | Nobody has to know where the words were |
| No index | A scan is fast enough, and an index can be wrong |
| Output is not searched | It would bury what was said |
| Deleting is final, with a simple question | Owner's choice. The box shows what is lost |
| A worktree goes only when nothing in it could be missed | It holds work, not history |
| What will go is written down first | A session with agents is several folders, and a crash can come between them |

## Out of scope

- **The model searching earlier sessions.** It can ask one that it knows of once [`session ask`](session-messages.md#asking) is built. It gets [notes](memory.md) that earlier ones left, and what [reflection](reflection.md) learned from them.
- **A trash folder.** Archiving is the way to put a session aside.
- **Importing an export**, and sharing through a service.
- **Tags and folders.** Titles and search come first.
