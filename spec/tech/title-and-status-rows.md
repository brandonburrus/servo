---
type: Technical Spec
title: Title and status rows
description: "The planned tui.components keys: which built-in components and owner programs the terminal's title row and status row draw, and in what order."
tags: [spec, tech, tui, config]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Title and status rows

**Status**: Draft for review, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F155`) · **Decisions**: [ADR-0011](../adr/0011-config-shape-and-trust.md) · [ADR-0037](../adr/0037-modular-prompt-adornments.md) · [ADR-0040](../adr/0040-user-hooks-and-mcp-elicitation.md)

The terminal's title row and status row are fixed today: each draws the same pieces in the same
order, and `tui.components` is refused with a hint. This spec makes both rows lists of named
components that config arranges, adds six components, and lets the owner put a program's output in
a row or hand a whole row to one program. The two rows beside the prompt field are not configured.

## Configuration

```jsonc
"tui": { "components": {
  // The defaults. They draw what the two rows draw today.
  "titleline":  { "left": ["cwd", "branch"], "center": [], "right": ["tokens"] },
  "statusline": { "left": ["model", "effort", "preview"], "center": [], "right": ["hints"] }
  // An entry is a built-in's name, or a program:
  //   { "command": "/usr/local/bin/git-state", "args": ["--short"], "refresh_s": 5, "timeout_s": 2 }
  // One program can take a whole row in place of the three lists:
  //   "statusline": { "command": "/usr/local/bin/my-status", "args": [] }
} }
```

- **A group that config sets replaces that group whole.** A group left out keeps its default, `[]`
  empties it, and a row with three empty groups is drawn blank and keeps its place.
- **Limits.** A group holds at most 8 entries, and the two rows together hold at most 4 programs. A
  built-in appears once across both rows. A program may repeat. `refresh_s` is 1 to 3600, default 5,
  and `timeout_s` is 1 to 30, default 2, both in whole seconds. `args` defaults to `[]`.
- **A project file may arrange built-ins, and only user config may name a program.** A list of
  names only chooses what is drawn, as the other `tui` rendering keys do. [Security](#security).
- **A change applies after `/reload`.** The other `tui` keys wait for the next session, because they
  change how a transcript already drawn is folded. A row holds nothing from before.
- **A box keeps its keys.** While a list, a question, a page, or `/keybinds` has the keyboard and
  neither row holds `hints`, the status row draws its default layout, where those keys are taught.

| Config error | Message, after the file's name | Hint |
|---|---|---|
| An unknown name | `sets tui.components.titleline.left[1] to "modle", which is not a component` | `use cwd, branch, tokens, model, effort, preview, hints, title, session, context, sandbox, jobs, or mode, or an entry with command` |
| A name used twice | `sets tui.components.statusline.left[2] to "model", which tui.components.titleline.left[0] already draws` | `a component is drawn once; remove one` |
| A program in a project file | `sets tui.components.statusline.right[0].command, which only user config may set` | `move the entry to ~/.servo/config.json; a cloned repository must not be able to run a program on your machine` |
| A relative `command` | `sets tui.components.statusline.command to "status.sh"` | `expected an absolute program path` |
| `command` beside a list, a ninth entry, or a fifth program | `sets tui.components.statusline to more than it holds` | `a row is three lists or one program; a list holds 8 entries and the rows hold 4 programs` |

## Built-in components

| Name | Draws | Role | Draws nothing when |
|---|---|---|---|
| `cwd` | The session's folder, with `$HOME` as `~` | `Dim` | Never |
| `branch` | `⤷` and the branch name, 1 cell after `cwd` when it follows it | `Accent` glyph, `Dim` name | The folder is not on a branch |
| `tokens` | The last reply's counts, `820 in · 1.2k out`, then `· 420 reasoning` when reported | `Dim` | No reply has reported usage |
| `model` | The model the next turn asks | `Prose` | Never |
| `effort` | The reasoning effort, capitalized, such as `High` | `Dim` | No effort is in force |
| `preview` | `…` and the last line of the reply being written, at most 40 cells | `Dim` | No reply is being written |
| `hints` | Up to 4 pairs of a key and a verb for whatever has the keyboard, each pair its own piece | Keys `Prose`, verbs `Dim` | No taught action has a key |
| `title` | The session's title (`SessionRef::title`), at most 40 cells, cut with `…` | `Dim` | The session has no title yet |
| `session` | The session ID, all 26 characters | `Faint` | Never |
| `context` | The last request's input tokens as a percent of the model's window, such as `24%` | `Dim`, and `Warn` from 80% | The window is unknown, or no reply has reported input tokens |
| `sandbox` | The executor's ID, such as `macos`, or `No sandbox` | `Dim`, and `Warn` for `No sandbox` | The session cannot report its posture |
| `jobs` | Running background jobs, `1 job` or `3 jobs` | `Dim` | None is running |
| `mode` | The editing mode's name, as [vim editing](vim-editing.md) writes it (`S300`) | `Dim` | Vim editing is off |

`cost` and `lines` arrive with [visibility](visibility.md#the-title-row) (`S552`), `permission_mode`
and `agents_waiting` with [permissions](permissions.md#modes) (`F38`). Those specs add them to the
default lists. Until then each is refused with a hint naming the ID. `context` is read when a reply ends.

## Script components

A script entry runs a program and draws the one line it prints. It follows the command handlers of
the `hooks` plugin ([plugin system](plugin-system.md#hooks)). The program reads this on its input:

```json
{ "version": 1, "row": "statusline", "group": "right", "columns": 120,
  "session": "01MAHZAS1K8D4T7W2X9QF3B6NE", "title": "Fix the parser",
  "cwd": "/Users/me/servo", "branch": "main", "model": "anthropic/claude-sonnet-5-6", "effort": "high",
  "tokens": { "input_tokens": 820, "output_tokens": 1200, "reasoning_tokens": 420 },
  "context": { "used_tokens": 48211, "window_tokens": 200000, "percent": 24 },
  "busy": false, "jobs": 0 }
```

| Rule | What it means |
|---|---|
| What it reads | The JSON above. `title`, `branch`, `effort`, `tokens`, `reasoning_tokens`, and `context` are `null` when the matching built-in would draw nothing. No message, command, output, or preview is included. Every string passes through the session's redaction (`SessionRef::redact_text`), which writes `[redacted]` in place of a secret, as a hook's payload does |
| How it runs | `command` is an absolute path, run directly with no shell, in its own process group, with the session's folder as its working folder. The environment is cleared and then given only `PATH`, `HOME`, `TMPDIR`, `TMP`, `TEMP`, `USER`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`, `SYSTEMROOT`, and `PATHEXT`, the list a hook handler gets |
| When it runs | Once after the first frame, then whenever its input differs from the input of its last run, at most once per `refresh_s`. An entry never has two runs at once. A run that passes `timeout_s` is killed with its process group |
| Never while drawing | Runs happen on a background task. A frame draws the last line the entry printed, and a new line asks for one frame |
| What it prints | The first line of standard output, read as UTF-8, at most 200 characters, and the rest of the line is cut. Servo keeps 4 KiB of output, drains the rest, and discards standard error. Control characters and every escape sequence except colour codes are removed, a tab becomes one space, and a line that is empty after that draws nothing |
| Colours choose a role | 30 `Faint`, 90 `Dim`, 31 and 91 `Alert`, 32 and 92 `User`, 33 and 93 `Warn`, 34 and 94 `Steer`, 35 and 95 `Paste`, 36 and 96 `Accent`, 37 and 97 `Prose`, and 0, 39, or no code `Dim`. Code 1 is bold until 22 or 0. `38;5;n` from 0 to 15 is read as the matching code. `38;5;n` from 16 to 255, 24-bit `38;2;r;g;b`, every background code, and faint, italic, underline, blink, reverse, and strike are dropped, and the text keeps the tone it had |
| A whole row | `command`, `args`, `refresh_s`, and `timeout_s` in place of the three lists hand the row to one program, counted as 1 of the 4. It reads the same JSON with `"group": null` and prints one line of at most 500 characters, drawn from the left edge and cut at the row's width. `command` beside `left`, `center`, or `right` in one row is an error |

## Narrow terminals

Pieces in a group are 2 cells apart, and so are groups. A script is one piece, and `hints` is one
piece for each pair. A row that does not fit gives up whole pieces in this order, which is today's
order with the center put in front, so the defaults give up what they give up today:

1. The center group, from its last entry to its first. The center is drawn centered on the row, and
   a piece of it also goes when it would come within 2 cells of the left or the right group.
2. The right group, from its first entry to its last, so the entry at the edge goes last.
3. The left group, from its last entry, while more than one piece remains.
4. The last left piece is cut to the cells there are.

**The list is the order.** [Visibility](visibility.md#the-title-row) wants line counts to go first,
then the token counts, then cost. With the right group `["lines", "tokens", "cost"]`, rule 2 does
that with no priority field, and cost sits at the edge.

## Security

| Rule | What it means |
|---|---|
| A program runs outside the sandbox, as the owner | Like a hook handler. That is why only user config may name one: in a project file `command` is the standard user-only error, whether or not the project is trusted |
| A row the user hands to a program stays that program's | A project's lists for that row are ignored |
| It is given no secrets | No ambient environment (provider keys, proxies, and `SERVO_*` variables stay out), no conversation text, and only redacted strings |
| What it prints goes to the screen only | Never to the model, the session log, or a plugin. It cannot block, approve, or change anything, so the feature adds no record |
| Where it differs from hooks | A trusted project may add hook handlers and may not add a script. The default timeout is 2 seconds, not 30. Servo keeps 4 KiB of output, not 1 MiB |
| The client runs every program | When the session is in another process ([detached sessions](detached-sessions.md#the-connection)), the client draws both rows. The host sends, with the other display settings in `state`, only the groups a project file set, which are lists of names. The client fills every other group from the user config it read itself, so a program path never crosses the connection and a host never runs one. A client that read no user config runs none. The host redacts the title before it sends it, because redaction is not offered on the connection |

## SDK additions

```rust
// Every type is `#[non_exhaustive]`. `Presentation` stays `Copy`, so the layout travels beside it.
pub struct Rows { pub titleline: RowLayout, pub statusline: RowLayout }
pub enum RowLayout { Program(RowScript),
    Groups { left: Vec<RowEntry>, center: Vec<RowEntry>, right: Vec<RowEntry> } }
pub enum RowEntry { Builtin(RowComponent), Script(RowScript) } // RowComponent: the built-in names
pub struct RowScript { pub command: PathBuf, pub args: Vec<String>, pub refresh_s: u32, pub timeout_s: u32 }
// `FrontendStart` gains `rows: Rows`. `SessionSurfaces` gains `fn rows(&self, cwd: &Path) -> Rows`.
```

## Failure modes

| What happens | What Servo does |
|---|---|
| A script has printed nothing yet | The entry takes no cells. A whole row draws its default layout |
| An exit code other than 0, a timeout, or output that is not UTF-8 | The last good line stays, and the run counts as a failure. Exit 0 with an empty line draws nothing and is not a failure |
| 3 failures in a row | The entry is turned off until `/reload`. It draws nothing, and a whole row draws its default layout. One warning in the transcript, once for each entry and not written to the session log: `Warning: /usr/local/bin/my-status timed out after 2s` (or `exited with 3`, or `printed text that is not UTF-8`), with the hint `tui.components.statusline is off until /reload` |
| The program is missing or cannot be started | Turned off at the first try, with the same warning ending `could not be started: <reason>` |
| A config error in `tui.components` | Startup stops, as for any config error. At `/reload` the rows keep the layout they had |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Time a frame waits on a program | 0 ms. With 4 programs that each sleep 10 s, keypress to render stays at most 16 ms | The harness's write to the frame line's `at_unix_us` |
| Added to a frame by 4 script pieces | p95 `render_us` at most 200 microseconds over the default layout | The frame trace (`SERVO_TUI_TRACE`) on a 120x40 pty |
| A program's exit to its line on screen | p95 at most 50 ms | The frame line's `at_unix_us` against the fixture program's own stamp |
| Cold start to first frame | Unchanged, at most 150 ms p95. No program starts before the first frame | The TUI bench |

## What this changes elsewhere

| Where | Today | Becomes |
|---|---|---|
| [config](config.md#configuration), the trust rule | A project may set "future `tui.components`" | A project may set the lists of built-in names in `tui.components`, and an entry that names a program is user-only. The hint for the old `title_left` and `status_left` keys stays, and the hint that `components` is planned goes |
| config, the planned block and the key list | Cite `F114`, `S393`, `S430`, `S433`, `F76`, and `F117`, which are transcript features and self-update | Cite `F155` |
| [DESIGN](../DESIGN.md#the-readout-the-title-row-and-the-status-row) | "The six `tui.components.*` keys"; the title row's colour going "to the retry or stop state"; "usage has no progress bar because the protocol carries no context window" | Two keys; the title row draws no such state, and a retry is on the readout; `ContextInfo::limit` carries the window. What it says each row holds is the default layout |
| [surfaces](surfaces.md#frontends) | Both rows are "a left group and a right group" | They gain the center group |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F155`.

| Area | Cases |
|---|---|
| Layout | No config draws both rows as today, at 120, 60, and 20 columns; each built-in in each group of each row; an empty group and an empty row; a center that fits and one that does not; a change applied by `/reload` and not before |
| Built-ins | Each one's nothing case; `context` at 79% and at 80%; `No sandbox`; `mode` with vim editing on and off |
| Scripts | Each mapped colour, bold, a 256-colour and a 24-bit code, a tab, an escape, 201 characters, two lines; the JSON it reads, with a secret in the title; no rerun on unchanged input; one rerun per `refresh_s` while input changes. A whole row: one program for each row; the cut at the row's width; the default layout before its first line and after it is turned off |
| Failures | Each row of Failure modes, with the warning shown once; each row of the config errors table, in a user file and a project file |
| Boxes and speed | A picker, a question, a page, and `/keybinds` with `hints` on neither row; 4 programs sleeping 10 s while keys are typed |
| Another process | A client with user config; a client without; a project's lists through `state` |

## Decisions

| Decision | Why |
|---|---|
| Only the title row and the status row are configured | The owner's choice. The rows beside the field already take plugin pieces by slot ([ADR-0037](../adr/0037-modular-prompt-adornments.md)) |
| A project arranges built-ins, and only user config names a program | The owner's choice. A cloned repository must not start a program on the owner's machine |
| A script is an entry, and one program can also take a whole row | The owner's choice, for full customization |
| The list order is the order pieces are given up | It is today's rule, and it gives `S552` its order without a second setting |
| A script's colours choose roles, and other colours are dropped | Nothing on the surface picks a colour behind a role's back, and a fixed colour is unreadable on some theme |
| Programs run in the client | It holds the user config, and a path a host sent is never run |
| A program is turned off after 3 failures | A broken one would otherwise start again every `refresh_s` |
| A program runs only when its input changed | The owner's choice. A clock or a battery level is redrawn when the session next changes |
| `model` and `hints` may be removed | Full customization was asked for. The defaults keep them, and a box still gets its keys |

## Out of scope

- **The two rows beside the field.** A plugin's adornment keeps its slot, cannot be placed on the
  title or the status row by name, and a plugin cannot add a component.
- **A program that stays running**, prints more than one row, or takes keys or clicks, and
  **options for one component**, such as a width or a format. A script covers those.
