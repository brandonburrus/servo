---
type: Technical Spec
title: Surfaces
description: "The CLI command surface and the frontend contract: headless, headless frontend, TUI, and the planned serve frontend."
tags: [spec, tech, cli, tui]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# Surfaces

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0003](../adr/0003-fixed-loop-drivable-sessions.md)

Every surface is a plugin chosen by id, except `servo run`, which is a command line rather than a frontend. A surface that is missing is a parse or startup error, never a silent fallback to another one.

### CLI surface

| Command | Behavior |
|---|---|
| `servo` | Start a new interactive session in the TUI |
| `servo app` | Planned: open the desktop app against the current workspace |
| `servo web` | Planned: run the web app locally on loopback and print its URL once it is listening |
| `servo help [command [subcommand...]]`, `servo --help`, `servo -h` | Show the top-level command index or help for the named topic |
| `servo --version` | Planned: print the version, commit, and build target without resolving config or credentials |
| `servo update [--check]` | Planned: compare the running version with the available release and install only on an explicit request |
| `servo run [--events jsonl] [--no-stream] [--commands LEVEL] [-q\|--quiet] [-m\|--model M] [--resume[=ID]] <task\|->` | Headless run (see Frontends) |
| `servo session [ls] [--all] [--json]` | List sessions for the current directory (or all of them), newest first; `ls` is the default sub-command |
| `servo session resume [id]` | Resume the given session, or the latest one in the current directory, in the frontend |
| `servo session fork <id> [--at <turn>]` | Planned: start an independent, resumable session from a completed turn without changing the source log |
| `servo session inspect --system-prompt [--json]` | Render the system prompt, tool schema, and per-contribution sizes for the current config |
| `servo session inspect request <session> <seq>` | Planned: reconstruct a request body and verify its hash. The current command parses but exits 2. |
| `servo provider [ls\|show\|add\|remove\|test]` | Planned: inspect the resolved providers, and add or remove `providers.<name>`, keeping keys in the keychain |
| `servo plugin [ls] [--json]` | List the plugins this build links, in load order, with whether the settings left each on and the commands, hook points, and prompt blocks it contributes; `ls` is the default sub-command |
| `servo run --cmd <name> [args…]` | Run one installed command as the model would, with no model in the loop (debugging); needs no endpoint configured, and a name nothing hosts exits 127 |
| `servo run --resume[=ID] <task\|->` | Continue a stored session headlessly, with `--resume` alone meaning the latest one in this directory |

Commands group by subject rather than by kind: everything about stored sessions is under
`session`, and a debugging run of one command is a mode of `run`, not a sibling of it. A
sub-command is only ever named in its parent's page, so the index stays three lines long.
Each surface is its own command — `servo`, `servo app`, `servo web` — rather than a flag or
config key selecting a frontend, so a surface that does not exist is a parse error instead of
a runtime refusal, and a missing one is never swapped for another.

Resuming splits by surface, so a frontend and a script never contend for one command:
`session resume` opens the transcript in the frontend, and `run --resume` continues it without
one. The id rides on the flag (`--resume=01ABC`) rather than the next word, because the next
word is the task; a bare `--resume` takes the latest session in the current directory.

Arguments are parsed with `lexopt`, a single-dependency iterator with no derive macro; the
help text and the error messages are written out here rather than generated, because both are
product surface: every line is reviewed, and the two-line shape stays. `--json` output is stable.
Usage and configuration errors go to stderr as `error: <what>\n  hint: <fix>` and exit 2.

A model failure is the one error that is not a usage error: it exits 1, and the `error:` line is the `model.error` message. When the failure points at a key the person can change, one `hint:` line follows it naming that key — the auth variable for a 401 or 403, `base_url` for a 404 or 405 and for a connect failure, the model for a rejected body. A failure that says nothing about the configuration gets no hint rather than a wrong one. `--events jsonl` still writes the log to stdout, and the `error:` and `hint:` lines still go to stderr.

Help discloses progressively, because it is context a model reads and pays for. `servo --help`
(and `servo help`, and `-h`) is the index only: a usage line, the command list, and the pointer to
each command's own page. A command's arguments, options, and what it prints appear only for that
command — `servo run --help`, `servo session inspect request --help` — and `servo help <command>`
names the same page, following sub-commands: `servo help session inspect request`. An unknown
option's hint points at both: the index, then the command's page.

The rendered prompt does not depend on which model serves it, so
`servo session inspect --system-prompt` renders with no model set: on a machine that has not
been pointed at an endpoint yet it still validates the rest of the configuration and
answers. `servo run` and every command that makes a session still require a model.

A command whose surface was disabled or is not implemented exits 2. For example,
with the TUI disabled, `servo session resume` directs the user to headless
resume. A missing feature and a typo must not look alike.

### Frontends

A surface is chosen by id from the plugins the build links. `servo` asks for `tui`, and so does
`servo session resume`; a build without that frontend exits 2 naming the surface and what would
supply it rather than falling back to another one. The search reads the static plugin list, not
the loaded settings, so a config that will not load is reported as a config problem and not as a
missing surface. `servo run` is not a frontend: it is a command line with flags, JSONL output,
and eval exit codes.

- **headless** (in `servo-cli`, always present):
  - `servo run "<task>"` creates a session, sends the task, and waits until idle.
  - The final assistant text goes to stdout. Progress lines go to stderr unless `-q/--quiet`.
  - A tool call is one block on stderr, set off by a blank line: `$ <description>`, then `> <command>` per command line. `--commands LEVEL` decides how much of it is drawn — `description` keeps the sentence alone, `command` adds the command and is the default, `output` adds the output indented under the command. A failed call always shows its output and then one `!` line saying how it failed (exit code, signal, timeout, interruption), whatever the level; a call that succeeded says nothing beyond what the level asks for. Nothing else stands in front of the block. `-q/--quiet` keeps the block and drops the output and the progress lines, so a quiet run still says what ran.
  - The block is drawn in the surface's roles — `$` in the accent, the command with its `>` and the output at the metadata tone, `!` and `error:` in the alert tone, `warning:` in the warn tone — resolved per stream: a stream that is not a terminal, or one under `NO_COLOR`, gets no escape at all, so a redirected log stays plain text and `servo run | tee` reads as it looks.
  - `--events jsonl` writes every event as JSON lines to stdout instead, for Harbor. A line in words — a failure, a warning, a command a killed process left behind — still goes to stderr, so every line on stdout parses.
  - At exit the writer is asked to finish within a second, and waits for room when the queue is full: a last event behind a reader that stopped must not be what the process dies holding.
  - Exit codes: `0` completed, `1` error, `2` usage/config error, `3` interrupted. `4` is reserved for the budgeting plugin (`F12`).
  - The task can be read from stdin with `-`.
- **headless frontend** (also in `servo-cli`): what a build links when it has no terminal one.
  It opens a session through the manager, sends the task it was given, prints the answer, and
  closes with the reason the turn ended: the same exit codes as `servo run`, so a build without a
  TUI is scriptable in the same way. A resumed session takes the model it was asked for, or the
  one its log recorded. The model asked for reaches the manager with the resume rather than being
  switched after it, because the stored provider is chosen during the resume: a provider that has
  since been removed or lost its key would fail before a later switch could replace it. A turn
  that ends in an error says why before the resume line, since the exit code alone leaves nothing
  to read. A resume that found no session says so; every other reason it failed — a session
  another process holds, a config that would not load — is reported as it is, because
  "nothing to resume" would point at the wrong problem. The store's own refusals are where that
  distinction is drawn: an id that names no session, a directory that was made and never started,
  and a workspace with nothing in it are absences, and every other refusal keeps its own reason.
  - A wait that fails after the turn was sent, which is what a session ended under a provider
    panic looks like, is this run's failure and not a missing surface: it exits 1 with the
    reason and the log's own account of it, rather than exiting 2 with a startup hint.
  - The answer is written to stdout with a write that can fail. A pipe that went away is the
    reader's problem, not the session's: the run still closes, so the log ends the way a resume
    expects, and one line says the answer could not be written.
- **tui** (`servo-tui` plugin):
  - An event-driven ratatui app that renders from the broadcast stream only. It holds no conversation state beyond view state, and redraws on a stream item, a keystroke, or a tick.
  - Seven rows top to bottom when nothing is waiting: a title row, the transcript, a blank row, the queued dock (no rows when the queue is empty), a rounded prompt field, a blank row, and a status row. The blank rows are what keep the field from reading as part of the transcript above it. Components: transcript (Markdown via `pulldown-cmark`, code blocks highlighted with `syntect`), tool blocks, and a multi-line input with history at `~/.servo/history`. A warning printed into the transcript is wrapped rather than clipped, because the transcript does not scroll sideways.

  - A reply's own furniture is the surface's furniture: a heading takes the heading tone and bold, a bullet and a link's target sit at the metadata tone, a table separates its cells with the rule tone and bolds its header row, and inline code takes the accent with no fill. The one place a reply does not use those roles is a fenced block, which is drawn in the editor's own groups — a snippet is a snapshot of the editor rather than a piece of the surface. That palette is `plugins/tui/src/neonchalk.rs`: thirteen groups read from the author's scheme, keyword italic as the scheme weights it, `storage.type` owned by keyword because the bundled grammars give a definition's storage class and a primitive type the same scope, and regex left at the scheme's violet on purpose. A frame with no colour keeps the attributes and drops the hues. Line numbers are the one group with nowhere to land, because a block in a transcript has no gutter.
  - A tool block is three rows of evidence rather than one line of chrome: `$ ` and the agent's description at prose weight, `> ` and the command as it ran at the metadata tone, and the output under the command's own indent, quieter still. The outcome sits against the right edge of the description's row so the marks make one column down the transcript, and the description wraps with `$` on its first row only. The summary keeps that place while the description is one row and the two fit; otherwise it takes a row of its own above the command, because the end of a summary is a different fact and a clipped one is a lie. The command itself is never wrapped — a flag moved onto its own row reads as a different command — so it takes one row and the terminal cuts it. Output is the tail: the last four rows and `… N more lines` under them, unless the block is expanded, in which case every row wraps.
  - How much of a block is drawn is one setting, `tui.commands`, at `description`, `command` (the default) or `output`, and both surfaces read it. `command` is the level where a block explains itself without the transcript becoming a log nobody asked for; `description` is for skimming, `output` for reading results. A failure shows its output whatever the level, because the level is a calm-case preference rather than permission to hide a stack trace. The byte count is not drawn — the output already says how much came back — and neither is the block number.
  - A command that is still running shows a mark that turns and the word `running`; a settled one shows `✓`, `✗` or `■`. Only the mark takes a colour: the spinner is in the accent tone and the word beside it is metadata, dim like the command above it. One turn of the spinner is four frames on a 60ms tick, so it steps every 120ms, and the redraw it costs is the running block rather than the transcript.
  - A turn sent while another runs is queued, and the queue is drawn as its own dock directly above the field: a `Queued Messages` heading, then the two turns that run next behind an orange `◆` on the same band a sent turn uses, then `+ N more` when the queue is longer. The dock and a turn in the transcript are the same object at two edges of the surface — the words you typed, waiting rather than answered — and the heading is what says which one this is. The two shown are the oldest, because they are the ones about to start, so the dock reads top to bottom the way the transcript does.
  - A turn is your words behind a `◆` in the user tone, and the rows it fills share one band with the blank row above and the blank row below it, so a turn reads as a block rather than as a highlighted paragraph. Only an empty row is taken from the block above, because a block that ended on something keeps its last row as it drew it, and a turn that opens the transcript has no row above to take. A reply carries no mark while it streams: its growth is the signal, and a second thing moving on a page being read is not.
  - Expanding a block that elided lines reads the command's captured output file back, up to `EXPAND` bytes: the preview stays bounded and the whole output is one keystroke away without holding it all in memory. Whether the block holds the whole output is recorded when the output arrives, not compared against its length: a preview can be longer than the output it previews, and a comparison would then point at a capture whose rest is already on screen — or withhold the path to one that is not.
  - The title row says where the session runs: the working directory with `$HOME` folded to `~`, then the branch when the checkout is on one. Neither takes a colour. Its right side is where `context` and `cost` belong; the protocol carries no context window and the config refuses to price tokens, so it holds the last reply's token counts until they do, and the states that would otherwise pass unannounced — a retry naming its attempt, a stop in progress. Queued turns are the dock's, not the row's.
  - A line that is still naming a command opens one list, and it is part of the field rather than a panel over it: the field's own rounded top edge becomes the seam `├ ┤` the two meet on, so the field does not move and a reader sees one box that grew upwards. The list takes at most five rows, and every row it takes comes out of the transcript rather than out of the field. Its rows are one tone — the field's own grey, top, sides and bottom — with the name on the left and the summary against the right edge; the part of the name that was typed is bold and nothing is tinted. The picked row is marked by a dimmed fill and one brighter bar on its left edge, and its right edge stays plain, because the mark points into the row rather than boxing it. Filtering is a prefix match that never re-sorts, a name that is already whole has nothing left to offer and closes the list, and a line with no match keeps one row inside the box saying so: `Enter` still sends it as text, so the field is never a dead end. Up and Down move the pick, `Tab` and `Enter` finish the name with the space its arguments start after, and Esc closes the list without throwing the line away — only a key that changes the line opens it again.
  - The prompt field is a rounded frame — `╭ ╮ ╰ ╯` at the corners, `─` and `│` on the edges — drawn in the dim tone, so the field recedes and the act inside it is the only colour: the caret is the terminal's own, and the send control `→` closes the field's last row on every line length. It reports the future it is offering rather than a held key: dim on an empty field, in the steer tone when Enter starts a turn, in the queued tone with the word `queue` before it when a turn is running and the line sent would wait behind it. A held modifier is not observable — a terminal reports no bare ctrl — so the control never claims one.
  - The status row names the model on the left and the keys on the right (`Enter steer`, `Ctrl+J newline`, `Ctrl+C stop`), each a bright cap and a dim verb, and the queue key (`Ctrl+Enter queue`) joins them only while a turn is running, because that is the one time it changes what the next line does. The session id is not on the row: it is printed on the way out, which is the once a person needs it.
  - Both rows are one function: a left group and a right group with a two-cell gap. Which group survives being narrowed is the row's own business — the title keeps its left and sheds its right from the front, because where you are outranks what it cost; the status row keeps its right and drops the model instead, because the last hint is the way out of a turn that will not stop on its own. What is left over is clipped rather than taken away whole: a row that named nothing would read as a surface that knows nothing.
  - Warnings the manager returned when it opened the session are printed in the transcript, because the manager never prints: a repaired log or a skipped record is only visible if the surface says so.
  - Enter submits the turn and Shift-Enter (or ctrl-j) starts a new line; Up and Down walk `~/.servo/history` at the input's first and last line, and move within the line otherwise — unless the completion list is open, where they move its pick, since the list is in front of the field and Esc is what closes it. Ctrl-Enter is the alternate submit — announced as the queue key while a turn runs — but both keys arrive at the session's one `send()`, because the session contract has no submit mode: a line sent while a turn runs waits in the dock either way, which is why the control above reports waiting rather than the word the key carries, and why there is no setting yet that inverts the pair (`S297`). Ctrl-Enter is only distinguishable from Enter on a terminal that reports the modifier, which is what the keyboard enhancement mode above buys; where it does not, Enter takes the configured submit and nothing is lost.
  - A history write takes the lock next to the file without waiting, because it runs on the thread that draws: a send that meets another session's write keeps its prompt owed rather than freezing a frame. What is owed is written when the surface next goes idle and again on the way out, since a prompt typed into a session that then closed would otherwise be recalled by nothing. An owed prompt is written at the newest position, because sending it again made it newer than anything the file holds; leaving the file's copy where it was would recall it from a send that never reached disk. A `/new` or `/resume` carries the history into the app it puts up rather than loading a fresh one, so a prompt the file has not taken is still recalled after the switch.

  - The transcript is a list of rows, not a distance from the end: a reader who paged up keeps the rows they are reading while a turn streams past them, and only a view at the bottom follows what arrives. A redraw builds the lines for the blocks that changed rather than for the whole transcript, because a turn streams into one block and a long session is many.
  - The surface watches the session go idle as it drains the stream, so a turn whose finish event it will never see — a latched log write silences the event and the actor's warning about it — still ends visibly instead of leaving the prompt waiting on a turn that is already over. Whatever the stream already holds is folded before that wait is settled and before the surface finishes, because an item delivered late would otherwise re-arm a wait that is over. The drain ends at the event that closes the turn — it is written after everything the turn did, so folding only what a stream happens to answer with would leave a `tool.finished` behind and the settle would mark that command stopped though it succeeded — and a stream that answers nothing ready while items are still queued is read again rather than believed, with a short quiet and a two-second cap standing in for a turn whose closing event a latched log write never delivers. A turn that ended without saying so settles what it left open: the streaming reply is closed, a command still marked running is marked stopped rather than successful, and the queued prompt is dropped. A command the manager reaped is a note in the transcript saying what became of it, so a command that was stopped or could not be checked is not left looking like one that finished.
  - The terminal is put into keyboard enhancement mode when it supports it, and the mode is dropped on the way out and from the panic hook, so Shift-Enter is distinguishable from Enter without leaving the shell in a mode it does not expect.
  - Ctrl-C or Esc during a turn calls `interrupt()`. Ctrl-C with text on the line clears it; Ctrl-C at an idle empty prompt exits.
  - On the way out it closes the session with the reason the last turn ended — the outcome the session reports for it, which is the one to close on even when the finish never reached the log, with the folded log answering only for a resume that has ended no turn here — and prints `resume with: servo session resume <id>` after restoring the terminal, so the id does not scroll away with the screen. A turn still running when the surface leaves is waited for, and a session that cannot be asked how it ended leaves the turn unreported rather than clean: the close reason and the exit code then say error, because nothing observed that it went well. A turn that ended while a command was being awaited — or that the session answers with the moment it is asked, before the surface decides whether to wait — is read into the transcript before that reason is picked, so the close names the turn that ended last rather than the turn before it.
  - Every frame is timed. When `SERVO_TUI_TRACE` names a file the surface appends one line per frame with the render time and how long it was since the last keystroke and the last stream item; when the variable is unset the same span is a no-op, so nothing is written behind the screen the app owns. The stream item's span starts at the moment the session handed it to the stream, which travels with the item, so the wait between the fanout and the loop is in the number; an item replayed from the log has no such moment and is timed from the fold, a batch folded to build a transcript — at startup or across a switch — is timed from the fold it was drained at, and the drain that reads a turn past the moment it ended folds each item the way the live loop does, so an event that queued behind a command is still timed from when it was handed over. A run that named no trace file builds none of it.
  - A line that opens with `/` is not a turn. The surface routes it to the command the build registered under that name or alias, installs that set once before the loop starts, and runs it against a `FrontendServices` that prints, asks, picks, and switches sessions inside the same loop — so a command's output is a transcript block that is drawn like any other and is never logged. Taking the terminal back from a hook that panicked belongs to the draw rather than to the loop, because a command prints and asks on its own: every frame — the loop's and a command's — reclaims the terminal and clears the blank alternate screen it comes back on before drawing, and an ask keeps servicing that reclaim while it waits for an answer, so a ctrl-c that a cooked-mode terminal would have sent to the process still arrives as the cancellation the prompt offers. A name nothing registered is answered with one line naming `/help`. `/resume` reports a locked session inline instead of failing the surface, and a switch closes the session it replaces once the replacement is up; what the command printed before the switch moved to the new transcript rather than going with the app it was printed in. A command is awaited, so the loop is not reading the session or the keys while it runs: one that cannot finish without an idle session says so and returns instead of blocking, which is why `/model` mid-turn reports that the model changes between turns and leaves Esc to interrupt. An answer to an ask is submitted on a plain Enter; a modified Enter — the shift-enter and alt-enter that start a new line in a turn's prompt — starts a new line in the answer too, since a command may ask for more than one. An ask that is abandoned — Esc or ctrl-c — takes the half-typed answer with it, because the prompt line is the next turn's. A picker lists every row it is given rather than the first screenful: `/resume` can offer more sessions than fit, and a row the surface stopped drawing is a session nobody can reach.
- **serve** (planned): `servo serve --stdio` speaks the protocol in [protocols.md](protocols.md#serve-protocol).
