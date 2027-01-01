---
type: Technical Spec
title: Title line and status line
description: "The tui.components keys: the templates and owner programs that the terminal's title line and status line draw, and in what order."
tags: [spec, tech, tui, config]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# Title line and status line

**Status**: Built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F155`) · **Decisions**: [ADR-0107](../adr/0107-lines-are-templates.md) · [ADR-0011](../adr/0011-config-shape-and-trust.md) · [ADR-0037](../adr/0037-modular-prompt-adornments.md) · [ADR-0040](../adr/0040-user-hooks-and-mcp-elicitation.md)

The first and the last row of the terminal are lists of small templates that config arranges, such as
`{context.percent} context`. The owner can put a program's output in a list, or hand a whole line to
one program. The rows beside the prompt field are not configured here.

## Configuration

```jsonc
"tui": { "components": {
  // The defaults.
  "titleline":  { "left": ["{cwd} {branch}"], "center": [], "right": ["{context.percent} context", "{cost}"] },
  "statusline": { "left": ["{vim}", "{model}", "{effort}"], "center": [], "right": ["{hints}"] }
  // An entry is a template, or a program:
  //   { "command": "/usr/local/bin/git-state", "args": ["--short"], "refresh_s": 5, "every_s": 30, "timeout_s": 2 }
  // One program can take a whole line in place of the three lists:
  //   "statusline": { "command": "/usr/local/bin/my-status", "args": [] }
} }
```

- **A list that config sets replaces that list whole.** One left out keeps its default, `[]` empties
  it, and a line with three empty lists is drawn blank and keeps its place.
- **Limits.** A list holds at most 8 entries, and the two lines together at most 4 programs.
  `refresh_s` is 1 to 3600, default 5, `every_s` is 1 to 3600 and unset by default, and `timeout_s`
  is 1 to 30, default 2, all in whole seconds.
- **The nearest file that sets a list wins it.** A project may arrange templates, and only user config
  may name a program. A line the user gave to a program stays that program's. [Security](#security).
- **A change applies after `/reload`**, as the other settings of the main view do.
- **A list, a question, or a page keeps its keys.** While one has the keyboard, or a command that can
  be cancelled is at work, and neither line holds `{hints}`, the status line draws its default.
- A template is checked when config is read. A mistake stops the start and names the key and the file:
  `sets tui.components.statusline.left[1] to "{modle}", and {modle} is not a value`.

## Templates

A template is text with values among it.

| Part | Meaning |
|---|---|
| `{name}` | A value from the table below, in its own color |
| `{name:color}` | The value in `bright`, `dim`, `faint`, `green`, `red`, `amber`, `blue`, or `cyan`. Each stands for a role, so it follows the theme |
| `{{` | A brace |
| Anything else | Text, in `Dim` |

- **A template whose values are all empty is not drawn**, its text included. One of text alone always is.
- An empty value beside others takes one of the spaces around it with it.
- `{hints}` is an entry of its own, because each key is a piece of its own and keeps its colors.
- A bare name, such as `"branch"`, is refused with the template to write, because it would draw the word.

| Value | Draws | Role | Empty when |
|---|---|---|---|
| `cwd` | The session's folder, with `$HOME` as `~` | `Dim` | Never |
| `branch` | `⤷` and the branch | `Accent` glyph, `Dim` name | The folder is on no branch |
| `title` | The session's title, at most 40 cells | `Dim` | It has none yet |
| `session` | The session ID | `Faint` | No session is open |
| `vim` | `INSERT` or `NORMAL` ([vim editing](vim-editing.md)) | `User`, `Accent` | Vim editing is off |
| `model` | The model's [display name](config.md#display-names), after its provider's and a `Dim` ` / ` when another usable model has the same | `Prose` | Before a session is open |
| `model.id` | `provider/model`, as config writes it | `Prose` | The same |
| `provider` | The provider's display name | `Dim` | The same |
| `effort` | The reasoning effort, such as `High` | `Dim` | None is in force |
| `permission_mode` | `All`, `Manual`, or `Auto` | `Dim` | Never |
| `context.percent` | The last request's input tokens as a share of the window, such as `24%` | `Dim`, `Warn` from 80% | The window or the count is unknown, or the context was edited since |
| `context.used`, `context.window` | The two counts, such as `48k` | `Dim` | The count is unknown |
| `cost` | What the session and its agents cost ([visibility](visibility.md)) | `Dim`, `Warn` from 80% of a limit | A price is unknown |
| `diff.added`, `diff.removed`, `diff.files` | Lines added and removed, and files changed, in the session | `User`, `Alert`, `Dim` | Not known |
| `tokens.in`, `tokens.out`, `tokens.reasoning` | The last reply's counts | `Dim` | None was reported |
| `jobs`, `agents` | `2 jobs`, `1 agent` | `Dim` | None is at work |
| `sandbox` | `macOS sandbox`, or `No sandbox` | `Dim`, `Warn` | The session cannot say |
| `hints` | The keys for what has the keyboard | Keys `Prose`, verbs `Dim` | None is taught |

Every value is made safe before it is drawn: control characters and the marks that reverse text are removed.

## Programs

A program runs directly, with no shell, in its own process group and in the session's folder. It
prints the one line that is drawn.

| Rule | What it means |
|---|---|
| What it reads | Environment variables, one for each value but `hints`: `SERVO_LINE_` and the name in capitals with `_` for `.`, such as `SERVO_LINE_CONTEXT_PERCENT`. Numbers have no unit, `SERVO_LINE_CWD` is the whole path, `SERVO_LINE_COST` is in dollars, and an unknown value is an empty string. `SERVO_LINE_ROW` is `titleline` or `statusline`, `SERVO_LINE_COLUMNS` the width of the line, and `SERVO_LINE_BUSY` is `1` while a turn runs. The title passes through the session's redaction |
| What else it is given | `PATH`, `HOME`, `TMPDIR`, `TMP`, `TEMP`, `USER`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`, `SYSTEMROOT`, and `PATHEXT`, as a hook handler is. The rest of Servo's environment is withheld |
| When it runs | After the first frame of an open session, then when something it reads differs from its last run, and with `every_s` also after that many seconds. Never sooner than `refresh_s` after its last start, and never twice at once. One that passes `timeout_s` is killed with its process group |
| Never while drawing | A frame draws the last line each printed |
| What it prints | The first line of standard output as UTF-8, at most 200 characters for an entry and 500 for a whole line. Servo keeps 4 KiB and drains the rest. An empty line draws nothing |
| Colors choose a role | 30 `Faint`, 31 `Alert`, 32 `User`, 33 `Warn`, 34 `Steer`, 35 `Agent`, 36 `Accent`, 37 `Prose`, 90 `Dim`, and 91 to 97 as 31 to 37. 0 and 39 are `Dim`, and 1 is bold until 22 or 0. `38;5;n` from 0 to 15 is the matching code. Every other code and every other escape sequence is dropped |

## Narrow terminals

Pieces are 2 cells apart, and so are the lists. Except where a cut is
named below, a piece is drawn whole or not at all. Each key of `{hints}` is a piece. What does not fit goes in this order:

1. The center, from its last entry. It is centered on the line, and gives way when it would touch a side.
2. On the title line, the end of the last piece on the left, down to 40 cells. A worktree's folder and
   branch are often longer than the line, and nothing else on the screen says how full the context is.
3. The right, from its first entry, so what stands at the edge goes last.
4. The left, from its last entry, while more than one remains.
5. The last piece on the left is cut to the cells there are.

## Security

| Rule | What it means |
|---|---|
| A program runs outside the sandbox, as the owner | That is why only user config may name one. In a project file `command` is refused, trusted or not |
| It is given no secrets | No provider keys, proxies, or `SERVO_*` settings, and no message, command, or output |
| The names of its variables are its own | `SERVO_MODEL` and others are settings, so a program that starts `servo` would change them if the prefix were `SERVO_` |
| What it prints goes to the screen only | Never to the model, the log, or a plugin |
| The client runs every program | A host sends no program to a client that shows its session ([detached sessions](detached-sessions.md#the-connection)) |

## Failure modes

| What happens | What Servo does |
|---|---|
| It has printed nothing yet | The entry takes no cells. A whole line draws its default |
| An exit code other than 0, a timeout, or output that is not UTF-8 | The last good line stays, and the run counts as a failure |
| 3 failures in a row | It is off until `/reload`, with one warning: `Warning: /usr/local/bin/my-status timed out after 2s`, and the hint `tui.components.statusline is off until /reload` |
| It cannot be started | Off at the first try, with the reason |
| A config error at `/reload` | The lines keep what they had |

## Testing

| Area | Where |
|---|---|
| Templates and values | [`protocol/src/rows.rs`](../../protocol/src/rows.rs), [`readout/tests.rs`](../../plugins/tui/src/readout/tests.rs) |
| Config, its mistakes, and a project's part | [`core/src/config/rows.rs`](../../core/src/config/rows.rs) |
| Programs | [`readout/script/tests.rs`](../../plugins/tui/src/readout/script/tests.rs) |
| The two lines on screen | [`view/arranged.rs`](../../plugins/tui/src/view/arranged.rs) |

## Decisions

| Decision | Why |
|---|---|
| Templates, not named components | The owner's choice ([ADR-0107](../adr/0107-lines-are-templates.md)): a name fixes the words around a value |
| A program reads environment variables, not JSON | The owner's choice. A shell script reads them with no parser |
| A project arranges templates, and only user config names a program | The owner's choice. A cloned repository must not start a program on the owner's machine |
| The list order is the order pieces are given up | One rule and no priority setting |
| A program is turned off after 3 failures | A broken one would otherwise start again every `refresh_s` |

## Out of scope

- **The rows beside the field.** A plugin's adornment keeps its slot, and a plugin cannot add a value.
- **A program that stays running**, prints more than one row, or takes keys or clicks.
