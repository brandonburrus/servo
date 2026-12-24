---
type: Technical Spec
title: Vim editing
description: "The planned vim-style modal editing of the terminal's prompt field: its modes, commands, register, undo history, what Esc does, and how the mode is shown."
tags: [spec, tech, tui, keybindings]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Vim editing

**Status**: Approved by the owner on 2026-12-24, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F93`, `S300`) · **Decisions**: [ADR-0011](../adr/0011-config-shape-and-trust.md)

The prompt field today has a cursor and a few editing keys: no word motions, no undo, no register,
and no modes. This adds an opt-in vim mode to it: INSERT and NORMAL, a fixed set of commands, one
register, undo, and repeat. It applies to the prompt field, the one-line asks that reuse it, and
the field of a conversation opened from `/agents`. With the setting off nothing below applies.

The owner approved the config key, the commands, and what `Esc` does, as below.
A change to one goes back to the owner before it is built.

## Turning it on

`tui.editing_mode` is `"default"` (the default) or `"vim"`. Only the user's config may set it, as
with `tui.submit_while_running`, and a project file that sets it is an error naming the file and
the key. The terminal reads it when a session opens, so a change applies to the next session. Any
other value is an error: `tui.editing_mode is <value>, which is not an editing mode`.

## Modes

- **The field starts in INSERT**, where every key does what it does today. It returns to INSERT
  whenever Servo itself clears or replaces the line: when it is sent or run, put back after a
  refusal, cleared with `Ctrl+C`, cleared by a box or a page, or changed with the session, and when
  an ask opens or closes. A history walk and `Ctrl+E` keep the mode. `Enter` submits in both modes,
  through the keymap.
- **In NORMAL a plain character is a command or nothing.** One that is not in the table, `Space`
  included, inserts nothing, moves nothing, and drops an unfinished command: a count, an operator,
  `g`, `f`, `t`, `i`, or `a` that waits for its next key. The character after `f` or `t` is what to
  find, `Space` included. An unfinished command has no timeout.
- **The cursor in NORMAL sits on a character**, never after the last one of a line that has any.
  Leaving INSERT moves it one character left unless it is at the start of its line.
- **A paste is always text.** In NORMAL it goes in at the cursor as it does in INSERT, the mode
  stays NORMAL, and none of it is read as a command. A paste or attachment placeholder (`S229`)
  is one character to every command, as it is to every key today.

## Commands

| Keys | In this field | On a placeholder |
|---|---|---|
| `i` `a` `I` `A` `o` `O` | INSERT before the cursor, after it, at the first non-blank character, at the end of the line, or on a new line below or above | `a` enters after it, never inside |
| `h` `l` | One character left or right. They stop at the ends of the line | Crossed in one step |
| `j` `k` | One line down or up, keeping the column. On the last or first line they walk the prompt history, as `Down` and `Up` do | The cursor lands on it, not in it |
| `w` `b` `e` | Next word start, previous word start, word end. They cross lines | It is one word |
| `0` `^` `$` `gg` `G` | Line start, first non-blank, last character; first or last line of the field, or with a count that line | Same |
| `f`x `t`x `;` `,` | To, or just before, the next x on the line. `;` repeats it and `,` repeats it backward | No character of its label matches |
| `x` | Delete the character under the cursor into the register | Removed whole, with what it stands for |
| `d` `c` `y` then a motion or object | Delete, delete and INSERT, or copy that range. `cw` on a word ends at the word's end | A range that reaches it takes it whole |
| `dd` `cc` `yy` `D` `C` | The same on whole lines (`cc` leaves one empty line), and `d$` and `c$` | Its line goes with it |
| `p` `P` | Put the register after or before the cursor. Whole lines go below or above | A yanked placeholder comes back as one |
| `u` `Ctrl+R` `.` | Undo one step, redo one step, repeat the last change | It returns with what it stands for |
| `iw` `aw` `i"` `a"` `i(` `a(` | After an operator: the word under the cursor, the text between two `"` on the line, or the text inside the nearest enclosing `(` and `)` over lines. The `a` forms take the space after the word, or the marks. `i)` and `a)` are the same | It is a word, and a mark in its label is not a mark |

- **Counts multiply.** A count goes before an operator, a motion, or both: `2d3w` deletes 6 words.
  `0` is a motion unless a count has begun, and a count over 9,999 is 9,999. `3p` puts 3 times,
  `3u` undoes 3 steps, and `3.` repeats with 3 in place of the first count. A count before
  `i a I A o O` or a text object is dropped.
- **A word** is a run of letters, digits, and `_`, or a run of other characters that are not
  blank. Blanks separate words, an empty line is a word, and a placeholder is a word by itself.
- **Under an operator**, `e`, `$`, `f`, `t`, `;`, and `,` include the character they land on, and
  `j`, `k`, `gg`, and `G` take whole lines. `dw` on the last word of a line stops at the line's
  end, and `j` and `k` never walk the history.

- **Where the cursor ends.** After `p` and `P`, on the last character put, or at the first
  non-blank character of the first whole line put. After `y`, at the start of what was yanked.
  After `u` and `Ctrl+R`, at the start of the text that changed.
- **`aw` with no space after the word** takes the space before it. `i"` and `a"` with the cursor
  outside quotes take the next pair on the line, and an object that is not found does nothing.

## The register, undo, and repeat

- **One register.** `x`, `d`, `c`, `y`, and their line forms write it, and `p` and `P` read it. It
  holds the text, whether it is whole lines, which stretches were pasted, and what each placeholder
  stands for, so pasted text stays pasted after a put and is never read as a command or a mention.
- **It is never the system clipboard**, which `/copy` and the terminal's paste keep. It lives in
  memory for the life of the surface, across sends and session switches, and never on disk.
- **One undo step** is one NORMAL command with its count, or one stay in INSERT from the key that
  entered it (the `c` included) to the key that left it, pastes included. A paste in NORMAL, a
  keymap action that changes text in NORMAL, and what `Ctrl+E` brings back are each a step.
  Placeholders come back whole.
- **100 steps are kept**, and the oldest is dropped. A new change discards what could be redone.
  The history is cleared whenever the field returns to INSERT by itself, as listed above, and when
  a history walk replaces the line.
- **What only the history and the register still hold is at most 128 MiB**, files and pasted text together, as much as
  the [files of one line](terminal-attachments.md). A file counts once, however many steps name it. Past that, the
  steps farthest from the text as it is now go first, each as a whole. What is in the field is never dropped.
- **`.` repeats the last command that changed text**, `x`, `p`, and `P` included: its count,
  operator, and motion or object, and the text typed if it entered INSERT. It does not repeat a
  motion, a yank, `u`, or `Ctrl+R`.

## What `Esc` does

The first row that applies takes the key. Rows 3 and 4 are new, and the rest is today's order.

| Row | When | `Esc` |
|---|---|---|
| 1 | A box or screen has the keyboard: the approval box, then the question before leaving, the owner question, the `/agents` list, the force-stop question, an aside, a picker, a page, the `/keybinds` screen, or a slash command at work | What it does today: deny, keep, decline, close, or cancel |
| 2 | The completion list is open | Closes the list and keeps the line. The field stays in INSERT |
| 3 | The field is in INSERT | Goes to NORMAL. It never interrupts, and it does nothing else |
| 4 | NORMAL, with an unfinished command | Drops it |
| 5 | NORMAL, otherwise | In an ask, answers with nothing. In a conversation opened from `/agents`, goes back to the list. Else interrupts a running turn. Else, with background jobs running, opens the force-stop question. Else collapses expanded output |

`Ctrl+C` is unchanged in both modes: it interrupts a running turn, clears a line that has text,
and leaves on an empty one. With a turn running and the field in INSERT, `Esc` twice or `Ctrl+C`
once stops it. A voice recording's `Esc` ([voice](voice.md)) comes before row 3.

**Escape then a letter.** A terminal without keyboard enhancement sends `Esc` and then `j` as the
same bytes as `Alt+j`. Today an `Alt` character that nothing is bound to types the character, so a
fast `Esc`, `j` would type `j` and stay in INSERT. In vim mode, on every terminal, an `Alt`
character that no action is bound to is `Esc` and then that character, and this `Esc` only leaves
INSERT: it never closes, cancels, or interrupts. `Ctrl+[` is `Esc` when nothing is bound to it.

## Keys that still use the keymap

- **Every key that is not a plain character** resolves through the [keymap](surfaces.md#tui-keymap)
  in both modes: `Enter` and its alternates, the arrows, `Home`, `End`, `Backspace`, `Delete`,
  `Tab`, the transcript's keys, `Ctrl+A`, `Ctrl+W`, `Ctrl+E`, `Ctrl+O`, and `Ctrl+C`.
- **`Ctrl+R` is redo in NORMAL only when no action is bound to it.** No default binds it in the
  `prompt` and `transcript` set. A person's binding wins, and redo then has no key.
- **The completion list is open only in INSERT.** In NORMAL it is not drawn and takes no key.
- **History, the editor, and a running turn.** `Up` and `Down` are unchanged. `Ctrl+E` opens the
  editor between turns in either mode, and the field keeps its mode. While a turn runs both modes
  edit the draft, and `Enter` steers or queues as `tui.submit_while_running` says.
- **`/keybinds` lists none of the vim keys.** They are a fixed grammar with no rows in the keymap
  table and no entry in `keybinds.json`, and a plain character still cannot be bound in `prompt`.
  In vim mode its message line opens with `Vim editing is on. Its keys are fixed and not listed.`

## Showing the mode

- **The cursor shape.** The caret stays the real terminal cursor. In vim mode the surface writes
  `CSI 2 SP q` (a steady block) for NORMAL and `CSI 6 SP q` (a steady bar) for INSERT, when the
  mode changes and when it takes the terminal. A caret outside the field (the owner question, the
  `/keybinds` search) is drawn with `CSI 0 SP q`, the terminal's own shape.
- **It is given back** with `CSI 0 SP q` wherever the terminal is given back today: on exit,
  before a panic message prints, and while the editor has the terminal. With `"default"` no shape
  sequence is ever written.
- **The status row says it too.** The `mode` component draws `NORMAL` or `INSERT` after the effort,
  and is in the default layout ([title and status rows](title-and-status-rows.md)). A terminal that
  ignores the sequence still shows the mode there. Until `F155` ships, the status row draws the
  same word in the same place.
- **With a [detached session](detached-sessions.md#the-connection)** the mode, the register, the
  undo history, and the cursor shape are the client's, and so is the setting: a client reads it from
  the user config it holds, as it does its rows, and not from the host. The host receives only the
  finished line, through `send` and `steer`.

## What changes elsewhere

- [surfaces](surfaces.md#tui-keymap), "What cannot be bound": after "always get a person out and
  belong to no other action", add "In vim mode `Esc` in INSERT first leaves INSERT, so it gets a
  person out at one more press, and `Ctrl+C` is unchanged." After "is text wherever a line is typed
  or answered", add "except in the field's NORMAL mode, where it is a vim command or nothing".
  "Resolution" gains "In vim mode an unbound `Alt` character is `Esc` and then the character."
- The keybinds docs page, the prompt's `Esc` row: "Close the completion list if it is open.
  Otherwise, in vim mode with the prompt in INSERT, go to NORMAL. Otherwise interrupt a running
  turn," and the rest as it is. The page gains a "Vim editing" section with the table above.
- [DESIGN](../DESIGN.md) gains the cursor shapes, and [config](config.md) the user-only key.

## SDK additions

```rust
pub enum EditingMode { Default, Vim } // non-exhaustive; "default" (the default) and "vim"
// `Presentation` gains `pub editing_mode: EditingMode` beside `submit_while_running`.
```

## Failure modes

| What happens | What Servo does |
|---|---|
| A terminal without bracketed paste sends a paste as keys | In NORMAL they run as commands. Servo cannot tell them from typing |
| The surface is killed with no chance to restore | The cursor shape stays until the shell or the next program sets one |
| A person binds `Ctrl+R` or `Ctrl+[` | The binding runs, and redo or that `Esc` has no key |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| A NORMAL command to its frame, on a 10,000-character draft | p95 at most 1 ms | The TUI bench |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F93` (`S300`).

| Area | Cases |
|---|---|
| Setting | Off by default; `vim`; a bad value; a project file that sets it; a change applies to the next session |
| Commands | Every row of the table, on one line and on several, with a count, at both ends of the field, and on an empty field; a command with nothing to act on changes nothing |
| Placeholders | Each command across a held paste; a yank and put of one; a sent line carries the full text; a pasted `/` put at the start is not a command |
| Undo and repeat | A command, an INSERT stay with a paste in it, a paste in NORMAL, and an editor return as steps; the 101st step; pasting and deleting large images until the oldest steps go, and undoing what is left; redo after a new change; each clearing event; `.` after `cw`, `x`, and `p` |
| `Esc` | Each row of the order; after each unfinished command (`2`, `d`, `g`, `f`, `di`) with a turn running; in a conversation with an agent; a running turn needs two presses from INSERT and one `Ctrl+C`; `Esc` then a letter with and without keyboard enhancement; `Ctrl+[` |
| Around the field | A paste in NORMAL; the list hidden in NORMAL; `j` and `k` into the history; steering from NORMAL; the owner question box unchanged; a line put back after a refusal; one register shared with a conversation with an agent |
| Cursor shape | Each mode; restored on exit, on a panic, and around the editor; never written when off |

## Decisions

| Decision | Why |
|---|---|
| A user-only config key, not `keybinds.json` | The file maps one key to one action. A mode is how a person types, so it is theirs alone, as `tui.submit_while_running` is |
| `Esc` in INSERT never interrupts | The owner's choice. A vim hand presses `Esc` after every insert, and `Ctrl+C` still stops a turn in one press |
| The keys are a fixed grammar | A plain character cannot be bound where a line is typed, and operators with motions are not one key for one action |
| `Enter` submits in NORMAL | The owner's choice. Sending is the field's purpose in both modes |
| One register, never the clipboard, and it keeps paste marks | The owner's choice. A yank must not replace what was copied elsewhere, and pasted text is never a command, whatever route it takes back |
| An unbound `Alt` character is `Esc` then the character, on every terminal | One rule a person can learn. That `Esc` cannot interrupt, so a real `Alt` press costs nothing |
| The list shows only in INSERT | Its keys and the vim keys would compete, and nothing is typed in NORMAL |
| A conversation with an agent has it | It is the same field for the same hands. `Esc` in NORMAL goes back there, as `Esc` does today |
| The owner question box is left out | Its `Esc` is `question.decline`, which is fixed, and its choices already use plain `j`, `k`, and `Space` |

## Out of scope

- **Visual mode, `/` search, `:` commands, macros, named registers, and rebinding the vim keys.**
- **`r`, `s`, `S`, `J`, `~`, `%`, `F`, `T`, `W`, `B`, `E`, and other text objects.** Each is a
  plain key that does nothing in NORMAL until a slice adds it.
