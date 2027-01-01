---
type: Technical Spec
title: Subagents
description: "The agents plugin: the `agent` command, agents as background jobs, definition files, read-only agents, worktrees, shared budgets, and the `/agents` page."
tags: [spec, tech, plugins, agents]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Subagents

**Status**: Built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F54`) · **Decisions**: [ADR-0056](../adr/0056-subagents-are-background-jobs.md), [ADR-0146](../adr/0146-the-model-or-the-user-acts.md), [ADR-0036](../adr/0036-session-owned-background-jobs.md), [ADR-0028](../adr/0028-worktree-plugin.md), [ADR-0029](../adr/0029-publish-the-budgeting-plugin.md)

A session can start other sessions to work for it. Each one, an **agent**, has its own
conversation, its own log, and one task. The model starts agents with the `agent` command,
the owner with `/agents`, and a script runs one with `servo run --agent`. This is the base
[workflows](workflows.md) (`F58`) build on.

The owner approved the commands, flags, config keys, file fields, and SDK names below.

## Constraints

- One model-facing tool: `agent` is a command run through `bash`.
- The loop is fixed. An agent is an ordinary child session and runs the same loop.
- Plugins depend only on `servo-agent-plugin-sdk`.
- An agent lives in its session's process, which can go on without a terminal
  ([detached sessions](detached-sessions.md)), and stops when that process does.
- The prompt says what `agent` does. It does not say when to use it or when not to.

## Terms

| Term | Meaning |
|---|---|
| Agent | A child session started through this plugin |
| Parent | The session that started it, which may itself be an agent |
| Tree | A top-level session and everything started below it |
| Job | Anything the session's background service holds. An agent is a job; a job need not be an agent |
| Definition | A Markdown file that names a kind of agent and sets it up |

## Architecture

```mermaid
flowchart LR
  M[Model] -->|agent, job| D[Dispatcher]
  O[Owner] -->|/agents, /jobs| P
  D --> P[agents plugin]
  D --> J[jobs plugin]
  P -->|start_child| B[Background service, in core]
  J -->|start| B
  B --> S1[Process]
  B --> Q[Tree scheduler, in core]
  Q --> S2[Child session]
  S2 -->|ended| T[Parent's next request or turn]
```

| Component | Responsibility | State it owns | When it fails |
|---|---|---|---|
| Background service (core), one per session | Holds that session's jobs, hands out their IDs, stops them at session end | The live jobs | A job it cannot stop is reported as unverified, as today |
| Tree scheduler (core), one per top-level session in the process | Slots, the queue, and what the tree has spent | The queue and running counts, in memory; spending is rebuilt from logs | Lost with the process: queued and running agents become `interrupted` |
| Child host (`servo-agent`) | Builds a child, and opens one again: directory or worktree, trust, executor, prompt, commands | None | The agent is `failed` with the reason |
| `agents` plugin | `agent`, `/agents` as text, definition files, the prompt index | None: everything it lists comes from the parent's log and the live jobs | Disabled: no agents can be started; stored ones stay readable |
| `tui` plugin | The `/agents` screen, as it draws `/keybinds` | View state only | Other surfaces get the text form |
| `jobs` plugin | `job` and `/jobs`, over the same service | Its records, as today | Disabled: agents still work |
| `budgeting` plugin | Limits over a tree | None of its own beyond the scheduler's totals | A log it cannot read stops requests that a limit applies to, as today |

## Agents and jobs

An agent is a job, so everything that works on a job works on an agent:

- **One set of IDs per session.** The service hands them out, so agent 3 and job 3 are
  never two things. An agent started by agent 3 is `3.1` to anyone above agent 3, and `1`
  to agent 3 itself.
- **`job list`** shows both, with a kind column. `--only agents` and `--only commands`
  narrow it. [`wake`](wakes.md) takes the same flag with `all` and `any`.
- **`job kill <id>`** on an agent is `agent stop <id>`.
- **`job logs <id>`** on an agent is refused and names `agent transcript <id>`, because an
  agent has a conversation and not an output stream.
- **Session end** stops both.

The one difference is delivery. A command reports back only if the model armed a [wake](wakes.md). An agent always
reports back, so a wake on agents decides only which of them have to end before an answer starts a turn
([results](#results)).

A command that an agent leaves running stops when the agent ends, because a session's jobs
end with it. `agent --help` says so, since a server an agent starts for its parent would
disappear.

## The `agent` command

```
agent start [options] "<task>"     start an agent in the background, print its ID
agent list  [--all] [--json]       this session's agents; --all adds agents below them
agent send  <id> "<message>"       redirect a running agent, or continue one that ended
agent stop  <id>...                stop agents and everything they started
agent transcript <id> [--tail N] [--full]
```

| Option | Meaning |
|---|---|
| `--agent <name>` | Use a definition |
| `--name <label>` | A short label for lists. Defaults to the definition's name |
| `--model <provider/model>`, `--effort <level>` | Override the definition, which overrides the parent's model |
| `--worktree` | Work in its own git worktree |
| `--read-only` | No write access to the project |
| `--fork` | Start with a copy of this conversation |
| `--max-requests`, `--max-tokens`, `--max-cost` | This agent's own limits |

A task can also come from standard input, so a long one needs no quoting. Each verb exits
`0` on success, `2` for a command that cannot be read or is refused, and `1` for any other
failure.

- **There is no `agent run`** ([ADR-0128](../adr/0128-no-agent-run.md)):
  `agent start` is the only way the model starts an agent, and its answer arrives through
  [results](#results), never as command output. A call that names `agent run` is a usage
  refusal, and the separate exits `1` and `4` it had go with it.
- **`agent start` returns at once**, also when the agent has to queue.
- **Waiting is [`wake`](wakes.md)**, a command of core, so it works without the `jobs` plugin. `agent wake` is refused
  with exit `2` and names the line to run.
- **The command's summary opens with what agents are for**, "Use to delegate work", so that a
  model that reads only the [command index](agent-loop.md) knows it. Neither the summary nor
  the help says when work is worth an agent. How to wait for one is the exception: both say to
  wait with `wake` and not `sleep`, as `job` does, because a session that sleeps holds its turn
  open for nothing.
- **An ID reaches only the caller's own agents** and those below them. Any other ID is
  unknown.
- **In the permission mode `manual`**, `list`, `transcript`, and `stop` only touch the
  session and run without a question. `start` and `send` ask, as any command that acts does
  ([permissions](permissions.md#how-a-command-is-decided)).
- `servo` verbs and these commands do not overlap: `agent` exists only inside a session.

### States

| State | Meaning | `agent send` |
|---|---|---|
| `queued` | Waiting for a slot | Added to its task |
| `running` | Anything that is not one of the states below | Reaches its next model request |
| `finished` | Its last turn completed, or a hook ended it on purpose, and it has no live agent, no armed wake, and no result it has not read | Starts a new turn, as in each state below unless it says otherwise |
| `failed` | A turn ended on an error or a hook fault | |
| `limited` | A limit stopped it, a budget's or another plugin's | Refused while the limit still holds |
| `stopped` | Stopped by the parent or the owner | |
| `interrupted` | Servo exited while it ran | |

An agent whose parent is an agent that has ended cannot be continued: nobody would read its
answer. `agent send` is refused and says to continue the parent first. A parent that is
closing counts as ended: whether it still goes on is decided in the same step that queues the
agent.

`finished` is decided under the same lock that `agent send` and a result's arrival take. An
agent whose last child just ended therefore reads that result before it can finish, and a
message never lands on an agent that is closing.

**What happens at `agent start`, and what waits for a slot:**

1. At the start, Servo checks the options, definition, model, and limits, makes the
   snapshot commit for `--worktree`, gives out the ID, and records it in the parent's log.
   Any of these can refuse the start, and then nothing is left behind. The agent sees the
   files as they were at this moment, however long it queues.
2. When a slot opens, Servo makes the worktree and the child session. A failure here makes
   the agent `failed`, with the reason as its result.

**An agent that has ended is closed** and its log lock released. `agent send` opens it again
through the child host and not as an ordinary resume, which would make it a top-level
session. It gets back its place in the tree, its depth, its parent's redaction and approval
policy, and the restrictions it was recorded with. This works the same after a restart, and
the ID does not change. An agent someone has opened directly with `servo session resume` is
locked, and `agent send` says so.

## What an agent starts with

- **A fresh agent** gets Servo's base prompt, the definition's skills and then its
  instructions after it, the project's instruction files, its command index, one block saying that its last message is
  its answer and that nobody can answer questions, and its task.
- **`--fork`** gives it the parent's messages, leaving out the reply whose `agent` call is
  still running. It keeps the parent's system prompt byte for byte, with the same model, so
  the provider's prompt cache can apply. Two things follow. A command it may not use is
  still listed, and is refused when called. And what a fresh agent's prompt would say about
  being an agent, its directory, and being read-only comes as a developer message instead.
  `--fork` cannot be combined with `--agent`, `--model`, or `--effort`. The copy is recorded
  the way a fork is, so what it cost is not counted twice.
- **Commands** are the parent's, narrowed by the definition's `commands`. A child never
  gains one its parent lacks.
- **`agent` is left out** for a fresh child at the depth limit, so it is not offered a
  command that would be refused.
- **Permissions are inherited, and stay the parent's.** The mode, the command and file entries,
  and what the owner allowed for the session ([permissions](permissions.md)) hold for every agent
  below it, at every depth. They are read live, so a change reaches a running agent from its next
  command, and one that is continued after a restart follows them as they are then. Neither a
  definition nor the config of the directory an agent works in, its own worktree included, can
  loosen them. Its session [opened directly](permissions.md#questions-from-agents) is held to them too.
- **It never prompts the owner by itself.** It has no `ask-user`, and a sandbox refusal is answered by
  the headless policy. An agent that needs an answer ends its turn with the question, and the parent
  replies with `agent send`. A command that needs permission is the exception: the question goes to the
  [surface that has the top session open](permissions.md#questions-from-agents).

## Results

When an agent leaves `running` for any other state, its parent is told, once per ending:

- **What it carries:** the ID, label, state, the branch if there is one, and the agent's last
  message in full up to the inline limit for command output. A longer answer is shortened and
  the whole text saved under the parent's `outputs/`. What the agent used is in `agent list`.
- **When:** at the parent's next model request if a turn is running, otherwise as a new
  turn. Results that are ready together arrive in one message. After a [wake](wakes.md#when-it-fires), no answer
  starts a turn before the agents it named have ended: all that were live, or the one with
  the ID. One that ends without an answer of its own, because it was stopped, counts as
  ended. The last call decides, `any` lifts the wait, and a turn that is running reads what
  is there in any case. The wait is not stored, so a restart lifts it as well.
- **How:** as two things with different authority. A developer message, written by Servo,
  holds only facts it knows: IDs, states, branches. The answers follow in their own
  message kind, sent in the `user` role, each between delimiters with a random token the
  agent never saw. An agent may have read hostile text, so its words must not arrive with
  developer authority or be able to close their own block.
- **An answer is never the owner speaking.** It runs no user-message hook, is not read for
  mentions or skills, and does not name the session. The `auto` permission reviewer
  ([ADR-0054](../adr/0054-command-permissions.md)) will not be shown it as the owner's words.
- A stop the parent asked for is not reported back to it. An agent that had finished before the
  stop reached it still delivers its answer.
- **No words a model chose are in the developer message.** The label is cut to a name of at most 40
  letters, digits, dots, and underscores with dashes between them, as it is in a
  [permission question](permissions.md#questions-from-agents), and a message a session further
  up sent to the agent is mentioned and not quoted.

**A headless run waits.** `servo run` follows the rule for `finished`: after a turn that
completed, it stays until no agent is live and every result has been read. It takes one turn at
a time and prints each, so a result that arrives during a turn never hides how that turn ended. A turn that
failed, was interrupted, or was stopped by a limit or a hook fault ends the run as it does today. Running
agents are stopped, stderr names them, and the exit code is that turn's.

`agent transcript` prints the messages, the commands with shortened output, and the
agents it started, from the log and through redaction. `--full` does not shorten. The
model needs the command because the sandbox hides session files from it.

## Limits

```jsonc
"agents": {
  "max_depth": 2,          // your session, its agents, and their agents
  "caution_at": 4,         // running agents before `agent start` adds a caution
  "max_running": 8,        // more than this wait in a queue
  "limits": {},            // defaults for every agent: requests, tokens, cost
  "models": {},            // names used in definitions, such as "sonnet"
  "allow_unenforced_read_only": false,
  "critic_model": "openai/gpt-6.2-sol",   // what /critic asks; set by its first use
  "global_dirs": [], "project_dirs": []   // when set, replace the default folders
}
```

- **Depth** counts sessions below the top one. `1` allows no nesting, and `0` turns agents
  off. The largest value is 255, the store's own limit.
- **`max_running` covers the tree.** The queue is first in, first out. The start of an agent
  records it, so it also holds for agents that are continued after a restart.
- **An agent that is waiting on its own agents holds no slot.** That is one whose turn has
  ended while its agents work. One waiting for the owner to answer a
  [permission question](permissions.md#questions-from-agents) holds none either. It takes a slot
  back, ahead of the queue, before its next model request. Without this, eight agents each waiting
  on a child would block forever. An agent that polls with `agent list` in a loop is not waiting
  and keeps its slot, so `agent --help` says to end the turn.
- **The caution** is one line in the output of `agent start`, stating how many are running
  and that each adds its own context and cost. It does not tell the model what to do.
- **A trusted project may only lower** `max_depth`, `caution_at`, `max_running`, and
  `limits`. `allow_unenforced_read_only`, `critic_model`, `models`, and `global_dirs` are user-only.
  A short model name in a project's definition is looked up in the owner's `models`. An agent can start
  none deeper than its own start allowed, whatever the config of its directory says.

## Budgets

A limit on a session covers that session and everything below it.

- Before each model request, `budgeting` checks the session that sends it and every session
  above it. The first limit that is reached stops the request, and the reason names whose
  limit it was.
- **`requests` is exact.** The scheduler keeps one set of totals for the tree. Checking
  every limit above a session and reserving the request is a single step under one lock, so
  parallel agents cannot pass a limit together. A request that is never sent gives its
  reservation back.
- **`tokens` and `cost` can be passed** by the requests already in flight, at most one per
  running agent, because a reply's size is not known until it arrives.
  `predictive_stopping` adds the estimated input of those requests before it decides.
- **`turns` is not shared.** It counts the owner's turns with a session, and an agent's
  turns are not the owner's.
- **An agent's own limit** comes from the flag, else the definition, else
  `agents.limits`. It can be larger than what is left above it, but the limit above still
  applies. Nothing is limited by default.
- **Totals survive a restart.** They are rebuilt from the logs of the whole tree.
- **The requests compaction makes to the summarizer count** once each is answered. They are
  in the session's own log, so they count after a restart too.
- With `budgeting` disabled, an option or definition that sets a limit is refused, so a
  limit is never ignored.

## Worktrees

`--worktree`, or `worktree: true` in a definition, gives the agent a linked git worktree on
its own branch, made by the same host path as every other Servo worktree.

**It is trusted as any linked worktree is** ([ADR-0072](../adr/0072-linked-worktrees-inherit-trust.md)):
while the main checkout is trusted and [what trust covers](config.md) is trusted there too, which
it is in a copy of that checkout. It then has the checkout's MCP server approvals too. A parent in a
worktree that was trusted by itself passes on a copy of that grant, and only when both have the same
config and agent definitions and the copy has no other skill. A file that trust covers and git ignores is not in the copy, so the agent runs
without it, and `agent start` names it.

**It works where its parent does.** The agent opens in the folder of its worktree that matches the
folder its parent works in, so its sandbox covers no more of the worktree than the parent's covers of
the checkout. A link on the way to that folder is refused.

**Servo goes through no link to make or open it** that is below `worktree.root` or inside the
checkout. `worktree.root` is [user-only](plugin-system.md).

**No repository hook runs.** The model can now cause host-side git commands, and a hook
folder inside the project, such as `.husky`, is something it can write. Every git command
Servo runs for an agent turns hooks, the file-system monitor, and commit signing off.

**What Servo writes to the repository for an agent is written in the sandbox too**: commits,
branches, and refs. A command can put a link below `.git/refs`, `.git/logs`, or `.git/objects`, and
git outside the sandbox would write wherever it leads. Reading is done outside, and never fetches
a missing object, because what fetches it can be a program that the project names.

**Filters stay on, inside the sandbox.** Git also runs the repository's filters, such as Git LFS's,
when it records files or writes them. Without them, files would be recorded or written wrong. A
filter can be a script in the project that the model has changed, so recording the parent's
changes, filling the worktree, and looking for what is not committed run in the session's sandbox, and
can write no more than a command of the agent could. The owner's [file entries](permissions.md#questions-from-agents)
hold for them as well.

**It starts from what the owner has now.** If the parent's checkout has uncommitted
changes, Servo records them as one commit on the agent's branch and starts there. It
includes staged, unstaged, and untracked files, and leaves out ignored ones. It is built
with a separate index, so the parent's checkout, index, and stash are not touched. The agent is
told that its branch starts with a commit of changes that were not committed, and that a push or a
pull request would include them. With nothing uncommitted, the agent starts at `HEAD`.

**The agent commits its own work** ([ADR-0146](../adr/0146-the-model-or-the-user-acts.md)). Servo commits nothing for it:

- **One that is about to end with files it has not committed is told once**, in a turn that Servo starts: how
  many there are and that nobody commits them for it, with the first twenty names as text from
  `git-status`. It commits or discards them and gives its answer again, because its last message is
  the one that is delivered. An agent that is cut short in that turn keeps the answer it had given.
- **What is not committed when it ends stays in its worktree**, which is then kept, also at the end of
  the session. That is how a stopped, limited, failed, or interrupted agent leaves its work, and one that
  chose to leave a file. The result says where the worktree is, how many files are not committed and
  their names, and that `agent send` can have the agent commit or discard them. An agent that the parent
  stopped sends no result, so `agent stop` and `job kill` print this.
- **Looking writes nothing to the repository.** Git compares a copy of the index with the last commit, in the
  sandbox, and its new objects go to the session's temporary folder. Each of its commands has 120 seconds. When git
  cannot tell, the worktree stays and the result says so.

**When the agent ends,** in any state, `interrupted` included:

- The result names the branch, the commits, and the changed files, and the command that
  takes only the agent's work. It depends on where the agent started and what it committed:

  ```
  # started at HEAD, and only added commits
  git -c core.useReplaceRefs=false cherry-pick 4be1c02..9d3f6aa
  # started from uncommitted changes, or merged or rewrote commits
  git -C ~/api -c core.useReplaceRefs=false diff-tree -p --binary 4be1c02 9d3f6aa | git -C ~/api apply --whitespace=nowarn
  ```

  The commits are named by their whole ids, shortened here. A tag can have the name of the branch
  or of a short id, and the branch can move after the result was read. Without
  `core.useReplaceRefs=false`, a ref below `refs/replace` can put another commit in the place of
  one of them. An agent in a worktree can write all three.

  The second form exists because git refuses to cherry-pick onto the files the parent still
  has uncommitted. Applying the difference works there, and leaves the agent's work
  uncommitted beside the parent's. If the parent has since changed the same lines, git
  refuses it and changes nothing. Both halves run at the root of the parent's checkout,
  because `git apply` silently skips files outside the folder it is run in. `diff-tree` is
  used because the owner's `diff` settings can break what `git diff` prints, and
  `--whitespace=nowarn` because `apply.whitespace` can change the work or refuse it.
- With no changes, the worktree and branch are removed.
- Otherwise both stay for follow-ups. At session end a worktree with everything committed is removed and the
  branch kept. `agent send` makes the worktree again when it needs one.
- **A worktree with an ignored file in it, such as `.env`, is never removed by itself**, and is
  named instead. No commit holds that file, and the owner may have put it there. A folder
  that is ignored as a whole, such as `target/` or `node_modules/`, counts as build output
  and does not keep the worktree.
- **What the agent started from is kept** under `refs/servo/agents/<session>/<label>`, also when
  the branch is removed. The parent goes on editing, so a commit of uncommitted changes can be the
  only copy of what the owner had then. Nothing removes these refs yet: that is for deleting a
  session (`F23`).
- **That ref also reserves the name.** A stored session still goes by the name of its agent's
  branch, to continue it or to clean up at its own end. A later agent with the same label gets a
  number even when the branch is gone, so neither can take the other's worktree.
- **A person's worktree may take the name once the branch is gone**, since `worktree.default_prefix`
  puts it in the same `agents/` folder. Its branch is marked in git config, where no sandboxed
  command can write, so the agent's session leaves it alone when it ends, and a message to the
  agent is refused while that branch exists.
- After a crash, the same steps run when the parent is resumed.

Servo never merges. Starting is refused outside a git checkout, in a repository with no
commits, during a merge or rebase, and together with `--read-only`.

**Without `--worktree`** an agent works in its parent's directory and can edit the same
files as everyone else there. `agent --help` says so.

## Read-only agents

`--read-only`, or `read_only: true`, runs every command of the agent with no write access to
the project. Its private temporary directory stays writable.

- **The sandbox enforces it.** The executor is built with the project left out of the
  writable paths, and with it the repository history that a linked worktree can otherwise
  write: objects, refs, and logs. The `macos` executor supports this.
- **An executor that cannot enforce it refuses the start**, unless the user sets
  `allow_unenforced_read_only` or the session that starts it is [read-only itself](starting-sessions.md#--read-only). The agent is then only told not to write, and every listing
  marks it `read-only (not enforced)`.
- **No grant can undo it.** The headless policy never allows a write to the project for a
  read-only agent, whatever `permissions.approval.roots` says.
- **An agent that starts in [plan mode](plans.md#what-can-be-written) is read-only** and stays so. One that can write takes no new work while the project is held.
- **Servo commands run outside the sandbox**, so each one has to honor read-only itself. A
  command says that it does when it registers, and a read-only agent is offered only those.
  `context`, `skill`, `job`, `agent`, and the `mcp-<server>` commands do.
- **It passes down.** Anything a read-only agent starts is read-only.
- It does not limit the network, which `sandbox.network` governs.

**MCP tools are checked by their tags.** An MCP server can tag each tool with
`readOnlyHint` and `destructiveHint`. In a read-only agent, `mcp-<server> <tool>` looks at
the tool's current tags before it calls:

| Tags | In a read-only agent |
|---|---|
| `readOnlyHint: false`, or `destructiveHint: true` | Refused, always |
| `readOnlyHint: true`, and not tagged destructive | Runs |
| `readOnlyHint` left out, and not tagged destructive | Refused, because the protocol says to assume an untagged tool can change things. Runs when an `allow` entry of the owner [spells out the server and the tool](permissions.md#how-a-command-is-decided) |

- A refusal exits `2` and names the tool and the tag, or the entry that would open it. Listing and
  `--help` still work, and the list marks the tools that cannot be called.
- A tag is the server's own claim, and the protocol says to trust it only from a trusted
  server. This stops an honest server's write tools. It does not contain a dishonest one.
- An agent that is not read-only is not affected by tags.

## Definition files

A definition is a Markdown file with YAML frontmatter. The body is the agent's
instructions.

```markdown
---
name: code-reviewer
description: Reviews a diff for bugs. Use after a change is complete.
model: anthropic/claude-opus-5-6
effort: high
read_only: true
commands: [mcp-github]
limits: { requests: 40 }
---

Read the diff first. Report only problems you can explain with a failing case.
```

| Field | Meaning |
|---|---|
| `name` | Required. Lowercase letters, digits, `-`, and `_`, up to 64 characters |
| `description` | Required. Shown to the model |
| `model`, `effort` | Default to the parent's model and that model's own default effort |
| `read_only`, `worktree` | As the options. Default `false` |
| `commands` | Globs of the Servo commands offered to it, such as `mcp-*`. Left out, it gets the parent's |
| `skills` | Names of skills it has read when it starts, as a list or one text with commas |
| `limits` | `requests`, `tokens`, `cost` |

**Where they are read from**, first match wins: `agents/` under `.servo`, `.agents`,
`.claude`, `.gemini`, `.opencode`, `.github`, `.copilot`, and `.cursor` in the project, then under the
same names in the home directory. Project folders are read only when the project is trusted.
A name found twice is reported with both paths. `agents.project_dirs` may name only an `agents/`
folder under one of these names, anywhere in the project but `.git`, `worktrees`, and `.worktrees`,
because trust covers only those. A file that cannot be read is a warning
naming it, and never stops a session. A file that is no definition, because its frontmatter
is missing or a field in it cannot be read, is passed over without a word: notes and files for
other tools live in the same folders. `--agent` with the name of such a file is refused and says
what is wrong with it. A file that gives a name and is broken otherwise keeps that name from the
files after it, so a project's `read_only: ture` never starts the user's agent of the same name.

**Skills** are what `skill <name>` prints, in the same `<skill>` block that `/<name>`
sends, and go before the instructions, which speak of them as what is above. They are the ones
the agent could load itself: found from the directory it works in, the project's only when it is
trusted, and without those that `disable-model-invocation` holds back. The start records their
names, and each opening reads them again. A skill that cannot be loaded stops nothing.
`agent start` says which one and why on stderr, and `servo run --agent` warns.

**Files written for other tools** use the same shape but not the same fields. No shared
standard exists, so Servo translates what it can:

| Their field | In Servo |
|---|---|
| `isolation: worktree` | `worktree: true` |
| `maxTurns`, `max_turns`, `steps` | `limits.requests` |
| `model: inherit` | The parent's model |
| `model` with a short name, such as `sonnet` | Looked up in `agents.models`; if missing, starting it is refused and names that key |
| Anything else, tool lists and permission fields included | Not used, and nothing says so |

Tool lists are not translated. They name another harness's tools, and Servo has one. What an
agent may run comes from `read_only` when the file sets it, and from the owner's command
permissions, which it inherits. The owner decided that an unused field is
no news: most files in these folders were written for another tool and have some.

**In the prompt**, the `agent` line is followed by each definition's name and description,
shortened to 60 words. The block is left out when the session has no `agent` command or
there are no definitions.

## The owner's side

**`/agents`** opens a screen over the transcript. The terminal frontend draws it itself, as
it does `/keybinds`, from what the session reports; another surface gets the list as text.
`/agents list` prints that text anywhere: the agents of this session when there are any, then the
name, model, description, and commands of each definition. The model is the one the agent would be
started with, or `inherit`, and the description is cut to its first sentence and 120 characters.


- It is a [page to look through](../DESIGN.md#a-page-to-look-through): the agents at work, then the ones that
  ended, the newest first in each, with an agent under the one that started it. A diamond in the mention
  purple marks one at work. The definitions come last, under `You can start`, and [other
  programs](program-agents.md) below them, under `External Agents`.
- The agents of a [workflow](workflows.md) stand under a row with its name and how far it is, also those that have
  ended while it works, each with the step it works for. Beside that row are what the workflow does, its state, cost, and
  steps. Enter opens it on `/workflows`, and `x` stops the whole run, after a question.
- Beside the list are the agent's task, what it is doing now, its state, model, cost, requests, branch, and
  number, and its answer once it has ended. The answer is read from its log for the row the cursor is on.
- Enter opens one agent's live transcript. From there the owner can type a message to it. On a definition it
  asks for a task and runs `/agents start --agent <name>` with it.
- `x` stops the selected agent and those it started, after a question that starts on keeping it.
- The terminal reads the definitions from the `help_section` of the `agents` command
  ([plugin system](plugin-system.md)), so it knows nothing of definition files. With the plugin off there are none.
- `/agents start [options] <task>` starts one without the model, with the options of
  `agent start`. Its answer arrives in the conversation like any other.

**Inline agent messages reserve one mark.** `🝔` in a purple tone is reserved in the
visual system for a future surface that draws agent or subagent messages inline;
nothing emits it today and no log or protocol value carries it yet.

**The parent is told when the owner steps in.** A message to an agent, a stop, or a start is
noted at the parent's next request, and the owner's words follow in a [`user` message](agent-mentions.md#contracts). The note does not start a turn, except for a stop when the
parent is an agent itself, which may be waiting for the one that was stopped.

**Interrupting** the parent's turn leaves background agents alone. **Quitting** with agents or jobs still going
asks first, naming how many of each, and offers to [leave them running](detached-sessions.md#quit), to
stop them, or to stay.

**`servo run --agent <name>`** runs a whole headless session as a definition: its
instructions, model, effort, commands, limits, and `read_only` or `worktree`. Flags on the
command line win. An unknown name exits `2` and lists the known ones. The session is a top one
and not an agent, so `agents.limits` does not apply and it is not told that it is an agent. Its
log does not name the definition, so a resume passes `--agent` again. A `bash` tool call cannot
use a definition with `worktree: true` without `--no-worktree`, as it cannot pass `--worktree`.

`agent` and `/agents start` obey the same limits. `servo` has no `agent` verb.

## Records and recovery

- **The child's log** is an ordinary session log and is the only record of what it did.
- **The parent's log is the only record of its agents.** `agent.queued` is written at the
  start with the ID, label, and full setup: task, definition name and text hash, model,
  commands, limits, `read_only`, fork, and the worktree's branch and starting commit. It is
  written again when an ended agent is continued, with what it was told.
  `agent.ended` says how each stretch of work ended, and whether anything is still owed to the
  parent about it: nothing is when the parent stopped the agent itself. `child.spawned` follows when the session exists. It keeps the kind `child`, so crash
  settlement finds agents as it finds other children, and gains the agent's ID. Opening an
  agent again reads its restrictions from here, so editing a definition later cannot widen a
  stored agent. `agent.directed` records what the owner told an agent past the parent.
- **Delivery is read from the log too.** `agent.report`, the message that carries results,
  names each agent and which of its turns ended. A result that is owed is delivered exactly
  when such a message follows its `agent.ended` in the parent's log and names the same turn, so a
  crash can neither lose nor repeat one. An agent that was continued before its answer was read
  can be owed several, and each is told.
- These are new event kinds, so the log's schema version goes up. An older Servo refuses
  such a log and says to upgrade, as it does today.
- **After a crash**, resuming the parent settles everything below it as ADR-0027 defines.
  Agents that were queued or running become `interrupted`, and the parent is told once, with
  any result that had not been delivered. The telling waits for the owner's next turn.
  Nothing starts again by itself.
- **A fork of the parent** does not carry its agents.

## SDK additions

| Addition | Purpose |
|---|---|
| `SessionOps::start_child(spec) -> ChildHandle` | Queue or start a child and return its ID. `spawn` stays as it is |
| `ChildHandle` | ID, state, `send`, `stop`, `subscribe`, and the last answer |
| `SessionOps::agents`, `SessionOps::agent` | The tree's agents with their state, and a handle for each, for a frontend |
| `ChildSpec` fields | Instructions added after the base prompt, `fork`, worktree, `read_only`, limits, label, definition, and `brief`, which the agent reads after its task and the session that starts it is not told |
| Background service | Hands out IDs, lists entries with their kind and label through a new type, and filters a wake by kind |
| `agent.queued`, `agent.report`, `WakeTrigger::Agents` | The start, the answers, and the notice that carries them |
| Invocation | A guard that pauses the call's timeout while a command waits. Only asking a question can do that today |
| Tree totals | Reserve spending against every limit above a session, for `budgeting`. Core commits a reservation once the request is in the log, and gives back one that is never sent |
| Executor context | `read_only`, and a way for an executor to say it can enforce it |
| `Command`, `Invocation` | A command says that it honors read-only, and is told when its session is |

Each is additive. A plugin built against today's contract still compiles.

## Security

- **An agent never has more access than its parent**: commands, directory trust, sandbox,
  redaction, read-only, depth, command permissions, and `hooks.handlers` all come from the parent.
  The handlers are those of the run's own session; what the agent's folder configures does not
  replace or add to them. Everything else can only get narrower.
- **Agent output is untrusted** (see [Results](#results)). The residual risk is a parent
  model that follows a report anyway; its own sandbox still applies.
- **Definitions are instructions.** A project's are read only when it is trusted, and trust
  covers their content, so changing one asks again. The digest that trust is bound to has to include them,
  which amends [ADR-0043](../adr/0043-content-bound-trust-and-host-enforced-narrowing.md): it covers
  the Markdown files directly in `agents/` under the folders [definitions](#definition-files) are
  read from, wherever in the project those are.
- **A copied working tree stays local.** It is a commit in the owner's own repository.
  Untracked files that are not ignored are in it, so pushing the agent's branch would push
  them. `agent start` says how many were copied, apart from the ID on standard output.

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| `agent start` returns, no worktree | p95 at most 200 ms | End-to-end test with the mock provider, which fails only at 5 s because CI machines are shared |
| A result reaches an idle parent | At most 100 ms after the agent's last event | In-process test |
| Overhead of eight running agents on typing in the TUI | Keypress-to-render stays inside its [existing target](quality.md#performance-targets) | `scripts/tui-bench.py` with eight mock agents |
| 200 agents queued, eight running | All finish; memory grows by at most 1 MB per queued agent | In-process test |

## Failure modes

| Failure | What happens |
|---|---|
| The provider fails after its retries | The agent is `failed` with the reason. `agent send` tries again |
| A shared limit runs out | Every agent stops at its next request, and the parent's next request is stopped too |
| The snapshot cannot be made | The start is refused with git's reason, and nothing is left behind |
| The worktree cannot be made once a slot opens | The agent is `failed` with git's reason, and the snapshot stays on its branch |
| Files are not committed when the agent ends | The worktree is kept. The result says where it is and names them |
| The agent's directory is gone when it is continued | A shared directory: refused. A worktree: made again from the branch |
| The parent's log cannot be written | No child starts, as today |
| The agent is open somewhere else | `agent send` is refused and names the process that holds it |
| A child ignores a stop | Its command is killed after the existing grace period, and the state is reported as it is |
| An ID is unknown | Exit `2`, listing the caller's agents |

## Testing

End-to-end tests with a scripted model must cover every row below. They are the acceptance
test for `F54`.

| Area | Cases |
|---|---|
| Running | Start two and get both results; `send` while running and after finishing; stop, including agents below it; `agent run` is refused as unknown |
| Jobs | One ID space; `--only` on `job list` and `wake`; `job kill` on an agent; `jobs` disabled |
| Delivery | During a turn, while idle, several at once, a long answer, a headless run that waits, and an agent that must read its last child's result before it finishes |
| Limits | The caution at five; the ninth queues; depth refused and the command hidden; agents waiting on agents at a full cap still finish |
| Budgets | A shared limit stops the tree; `requests` exact with eight in parallel; an agent's own limit; totals after a restart; `budgeting` disabled |
| Worktrees | Dirty, staged, and untracked files arrive; the parent's checkout and index are unchanged; each printed command takes only the agent's work, including an edit to a file that was already dirty, from a subfolder, and with the owner's `diff` settings; no repository hook runs; a filter in the project runs in the sandbox, and a filtered file is recorded and written as Git would; an agent about to end is told once what it has not committed, and commits it or leaves it; work of a stopped, a limited, and a killed agent stays and is named, and nothing is committed; no changes cleans up; an ignored file keeps the worktree and an ignored folder does not; the starting point survives cleanup and `git gc --prune=now`; each refusal |
| Read-only | A write is refused, and so is `git update-ref` from a linked worktree; a grant cannot allow it; it passes down; refused under `none`; an MCP tool for each row of the tag table, and a tag that changes while the agent runs; a command that does not honor read-only is not offered |
| Definitions | Precedence, untrusted project, a bad file, each translated field, unused fields reported |
| Recovery | Kill Servo with one queued, one running with uncommitted work, and one undelivered; resume; each result arrives once; continue each; a continued agent keeps its depth and restrictions |
| Owner | Start, message, and stop from `/agents`; the parent is told; quitting asks |
| Permissions | A parent's `deny` and `ask` apply two levels down, and what would ask is refused; an agent that is continued after a restart, and one whose worktree has a config of its own, are held to them too |
| Security | An answer that copies the delimiter format stays inside its block and out of the developer message; no wider command, trust, or directory |

Unit tests cover the queue, the slot rule, field translation, and budget sums. Core and the
new crate stay above their coverage floors.

## Decisions

| Decision | Why |
|---|---|
| An agent is a kind of job | One system for IDs, waking, stopping, and cleanup ([ADR-0056](../adr/0056-subagents-are-background-jobs.md)) |
| Results are delivered without asking | An answer nobody reads is wasted work |
| Fresh context by default | The parent writes a clear task, and the agent starts cheap |
| The prompt says what agents are for, not when to use one | The model decides when an agent is worth it |
| No `agent run` | One way to start an agent; the answer arrives as a message ([ADR-0128](../adr/0128-no-agent-run.md)) |
| The parent merges | Changes are reviewed before they land |
| The agent commits | It knows what belongs to its work ([ADR-0146](../adr/0146-the-model-or-the-user-acts.md)) |
| Read-only is enforced by the sandbox | `bash` is the only tool, so a tool list enforces nothing |
| Other tools' tool lists are not translated | They name tools Servo does not have. The owner's command permissions apply instead |

## Out of scope

- **Built-in agents**, but for the [critic](critic.md), which only the owner starts. Others would steer how the owner works.
- **Agents messaging each other.** Everything goes through the parent. Revisit when a
  workflow needs it.
- **Automatic merging.**
- **Agents that outlive Servo.** There is no background service.
- **TOML definitions**, which Codex uses.

[`/cost`](visibility.md#cost) shows what each agent spent, and [`/diff`](visibility.md#diff) what one
changed in its own worktree.
