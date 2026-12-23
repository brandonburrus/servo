# AGENTS.md

`servo-agent-tui` (plugin id `tui`) is the terminal frontend: one session on the
whole screen, drawn with ratatui from the session's broadcast stream, and the
built-in slash commands. It holds view state only; the conversation is whatever
`servo-agent-sdk`'s `SessionHandle` says. The look is `spec/DESIGN.md`, the
behavior is `spec/tech/surfaces.md`, and the user-facing pages are
`docs/content/latest/reference/configuration/keybinds.mdx` and
`reference/built-in-plugins/tui.mdx`. The composer features (paste, `@` mentions,
`!`, `Ctrl+E`, `/copy`, `/clear`) are `F28` and the keymap and `/keybinds` are `F93`
in `spec/roadmap/`.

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
- **Permissions have a module in each layer**: `app/permission.rs` (the question, its
  queue, and its keys), `app/permission/glob.rs` (a glob being settled on),
  `app/permission/spell.rs` (writing out what cannot be seen), `view/permission.rs`
  (the box), `frontend/permission.rs` (answers, config writes, the mode), and
  `commands/permissions.rs` (`/permissions`). The contract is
  `spec/tech/permissions.md`.
- **Keys are data.** Every key the surface answers is a row of `DEFS` in
  `keymap.rs`: the action, the place that takes it (`Context`), its `keybinds.json`
  id, its `/keybinds` label, its default keys, and whether a person may move it
  (`fixed`). `App::route`, `perform`, `App::handle`, and `answer`, the picker and startup loops in
  `surface.rs`, `Aside::key`, the status-row hints (`view.rs` `control_hints`), and
  the top edges of the picker (`picker.rs` `keys_line`), the answer box
  (`aside.rs` `keys_line`), and the force-stop question (`view.rs` `draw_force_stop`) all read the one `Keymap`, so a moved key is taught and
  answered everywhere. `keymap_file.rs` reads `keybinds.json` at
  startup, in `Interactive::run`, and its problems are startup warnings, never a
  refusal to open; `keymap_file::write` is the one writer, and refuses an edit the
  loader would not read back as asked. To add a key: add a row to `DEFS`, handle
  its `KeyAction` in `App::perform` (or where its context has the keyboard), and
  add it to the action table in `reference/keybinds.mdx`;
  `every_default_key_parses...` and `the_defaults_hold_no_conflict` keep the table
  honest. `Ctrl+E` (the `edit` action) is the editor and `End` is the end of a
  line: they are two actions, not one key.
- **`/keybinds` is the surface's own screen**, `keybinds.rs` (`Editor`), run as a
  modal loop in `Shared::keybinds` like a picker. `frontend::slash` intercepts the
  command by name, because a command only reaches the terminal through
  `FrontendServices`, which has no way to open a screen and must not grow one for
  this surface; the registered `Keybinds` command exists for `/help` and
  completion, and its `run` only errors. The screen never edits the keymap in
  memory: it writes `keybinds.json`, reads it back through the loader, and hands
  the result to `Shared::adopt`, so what is in force is always what the file says.

## Gotchas

- **Key resolution is per place, not global.** Prompt and transcript are one
  conflict set (`Keymap::focus`); completion, picker, approval, the answer box
  (`Context::Aside`, `Keymap::aside`), and the force-stop question (`Context::ForceStop`,
  `Keymap::force_stop`) each stand alone. The completion list and the approval box look keys up exactly (`Esc`, and
  `Tab` for the list, survive a held modifier) so `Shift+Up` still scrolls under an
  open list; the focus set retries the nearest weaker form of a key (`Alt+Shift+Up`
  is `Shift+Up`, `Ctrl+Alt+C` is `Ctrl+C`) but never turns Enter or a Ctrl
  character into a plainer key; a picker, the answer box, and the force-stop question retry every key down
  to the bare one.
  Modifiers a binding cannot name (Super, Hyper, Meta) stay part of the key, so
  `Super+Enter` is never `Enter`.
- **Fixed and reserved keys cannot be moved**: `Esc`, `Ctrl+C`, and the keys of a
  `fixed` action in the same set (`usable` in `keymap_file.rs`). Plain characters
  are bindable only in the picker, the answer box, and the force-stop question, because everywhere else a
  letter is text.
  Loosening either risks a surface with no key that interrupts a turn or denies
  an escalation.
- **Three boxes can want the field's place, in a fixed order**: the sandbox approval,
  then permission questions oldest first, then the owner question. `App::handle`,
  `App::paste`, and `View::from` each encode that order and must agree. A box that
  comes forward has to stand for `SETTLE` before `Enter` answers it.
  `stand_permission` starts that wait, mostly by way of `show_next_question`, so every
  path that takes a box down must reach it: without it the `Enter` that closed one
  box answers the next.
- **A permission question is answered on what it shows.** Everything in a
  `permission.requested` is spelled out by `spell_question` in `Conversation::sanitize`
  instead of stripped as the rest of the transcript is, and item positions move with
  the text. Until the draw has had the end of the text on screen (`Read::whole`),
  `No` is the only answer there is. `Read` is said back by the draw through a `Cell`,
  as the approval box does.
- **A permission question outlives the turn when it names no call.** A job asks while
  nothing runs, so `turn_finished` and `abandoned` drop only questions with a
  `call_id`, `Ctrl+C` on an idle surface refuses instead of leaving, and the box
  closes the force-stop pop-up, which would take its `Enter`.
- **"Always" is written before it is answered**, on a task in `Attended::saving`,
  because the config write is synced to disk. The box is gone by then, so the task
  answers whatever happens: a failed write answers for the session with a warning,
  and an answer the session does not take becomes a refusal. A question left open
  with no box would hold its call for good.
- **The answer box is modal and its close keys are two actions.** A command's
  `FrontendServices::aside` floats `aside.rs` over the transcript band: `Shared::aside`
  puts the box in `App.aside` and parks the reply on `Shared`, the loop takes it into
  its own `Reply` and polls it beside the stream, and the box drops it when it
  closes (`Reply::follow` asks the app, so a key, a session switch, and a second box
  all end it in one place). While the box is up `App::handle` gives it every key
  first and drops what it has no row for, and `App::paste` drops pastes, so the
  field is never typed into through it and Ctrl+C never interrupts the turn behind
  it. `aside.cancel` (`esc`, `ctrl+c`) is `fixed` so the box can always be closed;
  `aside.close` (`enter`, `space`) is the same effect on keys a person may move.
  They are two actions because `fixed` is per action and `usable` refuses Esc and
  Ctrl+C to any other one. `Keymap::closing` is the one key the status row and the
  box's edge name for closing. The box learns how many rows it has from the frame
  (`Aside::drew`, a `Cell`), because only the draw knows the wrapped height.
- **The force-stop question is modal too.** When the app is idle with
  `background_jobs > 0`, `Esc` sets `App.force_stop` instead of collapsing expanded
  output; `draw_force_stop` draws a centered three-row box cleared over the band
  (skipped under 3 rows or 12 cells). While it is up `App::handle` reads
  `keymap.force_stop`, drops pastes, consumes every key, and only
  `KeyAction::ForceStopConfirm` runs `Action::ForceStop`; `KeyAction::ForceStopCancel`
  and any unbound key close it without an action and reach nothing behind it, so
  Ctrl+C does not interrupt. `Action::ForceStop` calls `background.stop_all().await`,
  reports a failure in the transcript, refreshes the count, and redraws.
  `set_background_jobs(0)` closes the question. `background_jobs` is refreshed on
  open, switch, after force-stop, and every tick via `active_ids().len()`, and
  `draw_activity` keeps the readout row while jobs or prompt adornments show so the
  idle wedge spinner can turn; the built-in `BackgroundJobs` adornment draws the
  indicator in `DIM` in the above-right slot before the turn clock, so the clock
  stays visually last and sheds first when narrow. Prompt adornments are modular
  (`adornments.rs`): plugins contribute them through the SDK in `above-left`
  (after the activity word), `above-right` (before the clock), `below-left`, and
  `below-right` (in the reserved blank row, hidden while `/keybinds` is open).
  `adornments.rs` merges the built-in `BackgroundJobs` first regardless of the
  jobs plugin, and `view.rs` sorts each slot by `(order, registration index)`,
  draws each adornment's spans contiguously with at least one cell between
  adornments, flattens control characters to spaces, right-aligns right-edge
  pieces, and sheds the non-durable clock first, then right-edge whole pieces
  from the front, then trailing left pieces while more than one remains, clipping
  the last left piece to the row.
- **The surface and the session run on different threads.** The CLI's runtime
  is multi-thread so a blocking keychain read cannot freeze the frame, so frames
  go up between any two steps of the actor. `turn.finished` is broadcast only
  after its durable write, which can take tens of milliseconds: a finished reply
  is on screen while the turn is still running. The session counts itself idle
  later still, after what follows the turn, which is why leaving with nothing in
  flight on screen gives it `QUIET` to agree (`outcome_on_leaving`).
- **One `EventStream` for the life of the process.** The startup question's
  stream is handed to the surface that follows (`Shared::into_terminal`,
  `KeptTerminal::keys`) and never dropped while keys are still read. Dropping a
  crossterm `EventStream` wakes its global reader, and a wake nobody was blocked
  on stays pending; the next read returns on it (`WAKE_TOKEN` returns
  `Interrupted` from the middle of the batch), and when a key's readiness is in
  the same batch it is skipped. The terminal is edge-triggered, so that key sits
  unread and nothing says it is there: Ctrl+C typed just after the trust question
  never exited, about 3 runs in 100 under load. Do not create a second stream.
- `View` is a pure function of `App`: hints and the picker edge take the keymap
  through `View.keys`, so a snapshot depends on keys the test gives it
  (`Keymap::standard()` in tests).
- **Only what a window reads is laid out** (`view/cache.rs`, `view/scroll.rs`).
  A position is a unit and a row in it, and every move walks from one; nothing
  may need the total number of rows, or a long session pays for all of it on its
  first frame. `Settled::top` and `bottom` number each unit not laid out as
  `UNLAID` rows, so they are for counting page keys from and are never shown.
  Laying a unit out renumbers the rows under it: find a position before laying
  out anything above it. Transcripts of up to 128 units are laid out whole, so a
  test of the windowed path needs more than that.
- **Only the window is coloured.** Syntax highlighting is what a transcript costs
  (about 99% of a cold draw), so a settled unit is laid out unhighlighted and
  coloured when a window first shows it. The two layouts must be the same rows of
  the same words, or scroll positions drift
  (`code_takes_the_same_rows_with_and_without_its_colours`). A frozen view
  colours from live blocks only while their words are unchanged.
- **Call `preserve(at)` before changing a settled block** that leaves the view
  frozen. A frozen unit the reader has not reached is laid out from the live
  blocks when they do.
- **`draws` in `view/cache.rs` mirrors `reply_lines`** (which replies draw any
  row), because the gap between two commands is asked on every frame without
  laying anything out. `only_what_draws_rows_counts_as_between_two_commands`
  holds the two together.
- **`mark(from)` is for blocks that come, go or move; `touch(at)` for one that
  changed in place.** `mark` rebuilds every unit from there on. Anything a unit's
  rows depend on besides its blocks must be in its `Key`, or the cache serves
  stale rows; `view/journey.rs` holds the cache to a fresh render.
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
  in full. The one draft that is not recalled text is the one a history walk
  began from: `App::unsent` keeps its `Draft` and `Input::restore` puts it back
  at the end of the walk with the pastes still marked (written out in full), so
  a pasted `!` or `@` is not a command or a mention for having been walked away
  from.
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
  `mention::read` opens the canonical path once through `pinned`, which walks it
  from `/` one directory at a time with `openat` and `O_NOFOLLOW` on every name
  (so a directory above the file swapped for a link is refused, which
  `O_NOFOLLOW` on the last name alone does not do) and `O_NONBLOCK` on the file
  (a pipe does not hold the surface), asks type and size of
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
  `OPEN` and `CLOSE` and `split` together. Any `<file` or `</file` in a body is
  neutralised in any letter case and whatever follows it, because a model does not
  read tags as a parser does. `split` also takes the `\n[redacted N secret(s)]`
  count host redaction appends after the last block and keeps it with the typed
  words. `mention_notes` holds `(typed line, notes)` pairs: a note is drawn under
  the line it was typed in when that line's `UserMessage` commits, so a line that
  queues behind a turn gets its own when its turn starts. The message is the line
  after host redaction, so `accepted` matches by the words around each
  `[redacted]`; a `UserMessage` hook that rewrites a line otherwise leaves its
  notes unshown, and `App::unsent` drops a line's notes when it is put back.
- **A `!` line is a tool block with `person` set.** `App::submit` hands a typed
  leading `!` to `shell()`, which returns `Action::Shell`; the block comes from
  the committed `shell.*` events, not from the action. The top of `App::event`
  maps them onto the `tool.*` arms with `person = true`, so there is one block
  kind. `person` heads the block by the command, opens it, keeps it out of
  condensed groups (`groupable`), and makes `after_command` settle to `Idle` (or
  `Thinking` when a line waits) instead of `Working`. A change to a `tool.*` arm
  must still hold for both. A person block never holds `output_path`: it is drawn
  open, host redaction changes `output_inline` and not the capture on disk, and
  reading the capture back at `shell.finished` would redraw what the live output
  held out. The status is `Executing` while it runs, which is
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
  which is safe only because one task draws and runs commands. Replies are read from the log, not the
  transcript (`clipboard::said` drains `subscribe(Some(0))`): the last non-empty
  `model.response` between one `turn.started` and the next. The transcript cannot
  tell a steered message from the one that opened a turn, so a reply read from it
  would end at a steer; a `!` command belongs to no turn.
- **`/clear` is `/new`.** `New` lists `clear` as an alias and prints the
  previous-session note through `services.print` before `switch_to`, only when
  the snapshot has turns or a session record (the session committed anything, a
  person's `!` command included); what a command prints is carried into the new
  app (`switch`'s `said`).

## Testing

- Unit tests sit beside the code and `insta` snapshots in `src/snapshots`. The
  E2E tests in `testing/e2e/tests/tui.rs` drive the real binary in a pty against a
  scripted model.
- An E2E test waits with `wait_until_idle` before it quits or types a line that a
  running turn would refuse or steer. The reply text and `SETTLED` (the surface
  is up) are both on screen while the turn is still closing.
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
  and their fold ([ADR-0030](../../spec/adr/0030-person-run-shell-commands.md)).
  This crate only calls it and draws the events.
- Published crate (ADR-0010); a change to its published surface follows the
  `release` skill.
