# AGENTS.md

`servo-agent-tui` (plugin id `tui`) is the terminal frontend: one session on the
whole screen, drawn with ratatui from the session's broadcast stream, and the
built-in slash commands. It holds view state only; the conversation is whatever
`servo-agent-sdk`'s `SessionHandle` says. The look is `spec/DESIGN.md`, the
behavior is `spec/tech/surfaces.md`, and the user-facing pages are
`docs/content/latest/reference/keybinds.mdx` and
`reference/built-in-plugins/tui.mdx`. The composer features (paste, `@` mentions,
`!`, `Ctrl+E`, `/copy`, `/clear`) are `F28` in `spec/ROADMAP.md`.

## How it fits

- `frontend.rs` is the loop: it selects over the session stream, the keys and a
  tick, and turns each `Action` the app returns into a session call. `surface.rs`
  holds `Shared` (the `App`, the `Screen`, the ratatui `Terminal` and the one
  crossterm `EventStream`) and is the `FrontendServices` a slash command sees.
  `app.rs` is state, event folding (`App::event`) and key routing; `view.rs`
  draws a `View` borrowed from the app and decides nothing. `commands.rs` holds
  the built-in slash commands.
- The composer: `input.rs` (text, cursor, paste ranges), `menu.rs` (the completion
  list), `files.rs` (the workspace index), `mention.rs` (`@` expansion),
  `editor.rs` (`Ctrl+E`), `clipboard.rs` (`/copy`).

## Gotchas

- **Paste is remembered as ranges.** `Input` keeps `pastes`, ordered byte ranges
  of `text` that arrived as a paste. Every edit goes through `splice`, which
  shifts, clips or splits them (typing inside a paste splits it in two; a delete
  that cuts a placeholder leaves plain text). A new way to change the text must
  use `splice`, or the ranges point at the wrong bytes.
- **A held placeholder is one character.** A paste over `HELD_LINES` (10) lines or
  `HELD_CHARS` (1,000) characters puts `[Pasted N lines]` in `text` and the real
  bytes in `Paste::held`. Cursor moves and deletes skip over the label whole
  (`outside_held`, `seek`). Anything that reads the field to send or hand off must
  call `draft()`, which swaps the label back, never `text()`.
- **`Draft` is what a send carries.** `take_draft` returns the expanded text and
  the pasted ranges; `Draft::typed_at(byte)` is how a typed `/`, `!` or `@` is
  told from a pasted one. `Input::replace` (history, the editor, a refused `!`,
  a `!` line shown before it runs) drops every range, so recalled or edited text
  counts as typed, and such a `!` line comes back with its held pastes written out
  in full.
- **The completion list is derived, never stored.** `App::list` rebuilds it from
  `(text, cursor)` on every draw and key. The only things kept beside the field
  are `closed` (Esc) and `walk` (the pick), both keyed by `(Input::edits(),
  anchor)`, so any change to the line reopens the list. A key that changes the
  line by a new route needs no code to tell the list; one that mutates `text`
  without `splice` would skip the edit count.
- **One list, two sources.** `Menu::of` reads a line starting with `/` as a
  command name (whole line), a line starting with `!` as nothing, and anything
  else as the `@` mention under the cursor. `App::list` drops the list when the
  anchor was pasted, and draws the range a row replaces in to the edge of any
  paste placeholder (`Input::outside`), because a word read out of the text can
  end inside a placeholder's label and replacing it would cut the paste in two. A
  mention opened with `@"` and never closed on its line ends at the cursor, not at
  the end of the line, so taking a row never deletes what was written after it.
  The workspace is read by `files::scan_in_background` on a
  thread, collected in `App::spin`, and started from `refresh_files` after a key
  press only when a typed mention is open and the last read is over `FILES_FRESH`
  (5 s) old. `ignore::WalkBuilder` runs with `require_git(false)` so `.gitignore`
  holds outside a repository, skips hidden entries, does not follow links, and
  walks sorted so the `SCAN_LIMIT` (20,000) cut is the same every time. A path with
  a quote, an angle bracket or a line break is dropped: no mention spelling could carry it back.
- **Mentions are expanded by the surface, not a hook.** `App::submit` calls
  `mention::attach` and parks the files in `App::attached` and the warnings in
  `mention_notes`; the `Send` and `Steer` arms in `frontend.rs` call `App::wire`
  once to append them. History, the docks and the transcript turn keep the typed
  line, so a new send path must go through `wire` or the files are lost. A hook
  would also read model-written text (a `delegate` task) and host files outside
  the sandbox, and `servo run` is deliberately not expanded. Only a typed `@`
  that begins a word is read; a pasted one, a `/` line and a `!` line never are.
- **Mention containment is the only guard.** `attach` reads host files directly,
  not through the executor. A path counts only if its canonical form is inside
  the canonical workspace and outside `SessionHandle::sandbox().protected_paths`
  (`App::protected`, read at start, on a switch and after every slash command so a
  `/reload` is honoured), and it is a regular file, UTF-8 with no NUL in the first
  8 KiB, at most 256 KiB (1 MiB for the line). The containment check is
  `canonicalize` then `strip_prefix` against the canonical workspace, the same
  test as `contained` in `plugins/context-files`, which plugins cannot share.
  Loosening it shows the model files the sandbox hides.
- **A mentioned file is opened once and checked again.** Checking a path and then
  reading it by name let a process that can write in the workspace swap the file
  for a link to a credential in between, and the credential went to the model.
  `mention::read` opens the canonical path once with `O_NOFOLLOW` (no link at its
  end) and `O_NONBLOCK` (a pipe does not hold the surface), asks type and size of
  the opened file, reads at most the limit plus one byte, and `open` then requires
  the path to canonicalize to the same place and to be the same device and inode,
  else the mention is sent as typed ("it changed while it was being read"). A name
  with a `"`, `<`, `>` or a line break is refused ("its name has characters a
  mention cannot carry"), because it is written into an attribute and read back.
  Keep the open-once order when you touch it. The `nix` dependency exists for the
  two open flags and is unix-only.
- **The expanded shape is parsed back.** The sent text is the line plus
  `\n\n<file path="rel">\nBODY\n</file>` per file, with `</file>` and
  `<file path=` escaped in a body. `mention::split` reads it back for the
  transcript, live and on resume, because the log records no mention. Change
  `OPEN` and `CLOSE` and `split` together. The tags a body could forge
  (`</file>`, `<file path=`) are neutralised in any letter case, because a model
  does not read tags as a parser does. `mention_notes` holds `(typed line, notes)`
  pairs: a note is drawn under the line it was typed in when that line's
  `UserMessage` commits, so a line that queues behind a turn gets its own when its
  turn starts, matched by the typed text.
- **A `!` line is a tool block with `person` set.** `App::submit` hands a typed
  leading `!` to `shell()`, which returns `Action::Shell`; the block comes from
  the committed `shell.*` events, not from the action. The top of `App::event`
  maps them onto the `tool.*` arms with `person = true`, so there is one block
  kind. `person` heads the block by the command, opens it, keeps it out of
  condensed groups (`groupable`), and makes `after_command` settle to `Idle` (or
  `Thinking` when a line waits) instead of `Working`. A change to a `tool.*` arm
  must still hold for both. The status is `Executing` while it runs, which is
  what lets Ctrl+C reach `interrupt()`. Busy without a turn behind it: the loop
  does not start its turn monitor while `App::person_running` (set at
  `shell.started`, cleared at `shell.finished`), because the session has no
  outcome to report for a command, and a monitor started anyway closed a session
  of only `!` commands as a turn that could not be reported on, so it exited with
  failure. A typed `!` line with a held paste in it
  does not run on the first Enter: `shell` puts the line back expanded with a
  warning, so what runs is what was read (text pasted from a page is not always
  the text the page showed). The `Enter Run` hint reads `View::shell`, which also
  requires the `!` to be typed.
  The `Action::Shell` arm calls `settle_placement` before `run_shell`, as a first
  prompt does: a command run in the checkout the surface started in, ahead of a
  first prompt that `worktree.auto` moves into a worktree, would leave its output
  in the session the prompt is not sent to.
- **The editor takes the terminal, and the loop waits for it.** `Ctrl+E` becomes
  `Action::Edit`, awaited inside the loop arm: `Shared::edit` resolves
  `$VISUAL` else `$EDITOR` (blank is unset), calls `Screen::suspend`, runs
  `editor::run`, calls `Screen::resume`, and empties both ratatui buffers by
  `swap_buffers` twice. It does not use `Terminal::clear`, which asks the terminal
  for its cursor position first and gives up before resetting anything when that
  goes unanswered. Nothing polls keys or the stream meanwhile, and `Shared::keys`
  is kept, not rebuilt, so crossterm's stream thread could in principle compete
  with the editor for stdin. The E2E editors are scripts that never read stdin, so
  no test covers it; a hand check with an editor that reads single keystrokes in
  raw mode from `/dev/tty` received every key, and `EDITOR=vi` is the check to
  repeat after touching this path. Between turns only: the editor shares the
  process group, so its Ctrl+C would reach the turn's interrupt watcher.
- **`/copy` has two routes and no fallback.** `clipboard::route` is pure: `ssh`
  (`SSH_CONNECTION` or `SSH_TTY`) or no tool found means OSC 52, otherwise the
  first installed of `pbcopy`, `wl-copy` (`WAYLAND_DISPLAY`), `xclip` (`DISPLAY`).
  A tool that fails or runs past 5 s is an error, ending with the first line
  it printed on stderr when it printed one (read for 200 ms, 512 bytes), never a
  reason to also send OSC 52. What is copied goes through `clipboard::plain` first, which drops
  terminal escapes, control characters other than line breaks and tabs, and
  bidirectional overrides (what the screen already hides), and the success line
  says how many were left out. The escape is written to stdout between frames,
  which is safe only because one task draws and runs commands. A reply is the last non-empty
  assistant text before the next user message, so a folded `<shell>` message
  ends one.
- **`/clear` is `/new`.** `New` lists `clear` as an alias and prints the
  previous-session note through `services.print` before `switch_to`, only when
  the snapshot has turns or a session record (the session committed anything, a
  person's `!` command included); what a command prints is carried into the new
  app (`switch`'s `said`).

## Testing

- Unit tests sit beside the code and `insta` snapshots in `src/snapshots`. The
  E2E tests in `testing/e2e/tests/tui.rs` drive the real binary in a pty against a
  scripted model.
- Rebuild before running one E2E test on its own: `cargo build -p servo-agent
  --bin servo` and `cargo build -p servo-agent-e2e --bin servo-fixture`. Selecting
  one package builds no other package's binary, so a stale `servo` tests old
  behavior. `task test:e2e` builds both.
- Use `cargo nextest` (what the repo uses). Plain `cargo test` runs the `commands`
  tests as threads in one process and one of them changes the working directory,
  so a few (for example `resuming_a_directory_with_no_session_says_so`) can fail
  there and pass under nextest.

## Relations

- Depends only on `servo-agent-sdk`; `task deps:rule` enforces it. The CLI
  (`servo-agent`) depends on this crate, so the editor handling is a copy of
  `servo config edit` in `cli/src/config.rs`, not a shared function.
- The core owns what `!` runs: `SessionHandle::run_shell`, the `shell.*` events
  and their fold ([ADR-0029](../../spec/adr/0029-person-run-shell-commands.md)).
  This crate only calls it and draws the events.
- Published crate (ADR-0010); a change to its published surface follows the
  `release` skill.
