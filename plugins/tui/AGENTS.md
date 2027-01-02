# AGENTS.md

`servo-agent-tui` (plugin id `tui`) is the terminal frontend: one session on the
whole screen, drawn with ratatui, and the slash commands that act on the terminal.
Those that act on the session are in `plugins/commands/`. It holds view state only;
the conversation is what the SDK's `SessionHandle` says. The look is
`spec/DESIGN.md` and the behavior is `spec/tech/surfaces.md`. The reasons behind
each file are in its comments: read them before you change it, and put a new
gotcha there unless it spans files.

## Rules that span files

- **The loop is the only reader of keys and the only drawer.** So it never waits for
  the session. Ask through `Attended::call`, or `Monitor::send` for a prompt
  (`calls.rs`): the call reaches the session at once and in order, and what it comes
  to lands in `Attended::land`, which drops it when another session is on screen by
  then. A wait with a limit is a state with a deadline that every pass looks at
  (`Settling`, `Asked`), never a timeout the loop sits in. Only `Ctrl+E` and a stop by the
  shell (`surface/stopping.rs`) are awaited, because the terminal is somebody else's meanwhile.
- **A slash command runs beside the loop, on a thread of its own**
  (`frontend/command.rs`), because a plugin's code may block. One runs at a time, what
  is sent meanwhile is held behind it, and it lands in `Attended::command_ended`. Each has a
  `JobId`, and only the one that is at work can end. It
  never reads a key: what it shows (`Shown` in `app/modal.rs`) is part of the `App`, the
  loop routes keys to it, and the answer goes back over a channel.
- **What the session's plugins contribute can change at any time**, since another terminal
  can have the session load them again. `Contributed` (`frontend/contributed.rs`) looks at
  `SessionSurfaces` with the clock and before the lines behind a command are read, so a host
  has to give the same `Arc` for what did not change.
- **What is sent goes through `Attended::send_placed`** (`frontend/placing.rs`), or the
  next line asks where the session belongs and can move it away from the turn already
  sent. Placing a session and reading the next one take the place of a command
  (`Running`), so nothing else is sent until they are over, and the line goes with them
  (`Outgoing`) to whichever session is on screen then.
- **The session can end before the surface does.** A command closes it before it shows
  the next, so a stream that is over (`Attended::over`) ends the loop only when no
  command runs, and is never polled again.
- **What the loop keeps of the session on screen is in `OnScreen`**, which a switch replaces
  whole. State that must not reach the next session goes there, and what the person keeps
  goes on `Attended`.
- **A switch closes a session that ends with this process and leaves any other.** What
  is said of one that is left is counted before the switch (`left_behind` in
  `frontend/placing.rs`), so a command says nothing of it: it cannot know.
- **A session can also go on somewhere else**, when another terminal sent its first message.
  So a stream that is over is asked about once, with the call that places a session
  (`Attended::follows`): it says where to go, that there is nowhere to go, or fails, and that
  is how a session whose process died is told from one that ended. What was typed is kept in
  each case.
- **A close outlives the switch.** `Calls::close` runs on its own task and is the one
  answer still heard after a switch. A session holds its log until it is closed, so a
  slash command waits for it first (`until_closed`), or `/resume` finds the log taken.
- **One thread reads the terminal** (`reader.rs`, held by `Keyboard` in `terminal.rs`). Never
  use crossterm's `EventStream` or call its `read` elsewhere: a second reader takes keys from
  the first. Whoever is given the terminal gets it through `Shared::lent`, which has the
  thread wait, or the program that is started loses its first key.
- **The session reads what a line names; the surface says where the names are**
  (`mention::names`, sent as `Input::expand`). Only here is it known what was
  pasted. The session refuses ranges that overlap or name no skill of its own, and
  with them the whole line.
- **A file is completed by the session too** (`files.rs`). `Attended::follow_files`
  has one question out at most and polls it once before the frame, so a session in
  this process answers in the frame of the key. Never wait for it anywhere else.
- **An agent that a line names is told by the session's model**, and the line stays the model's. The
  names come with the list of files, or are asked for by themselves for a line from the history
  (`App::wants_names`).
- **A line that names a skill is on screen before it is read** (`App::echoed`). Its
  files are put under it when the `user.message` comes, and a `skill_not_loaded`
  warning means it failed: `conversation.rs` finds the line for both.
- **Pasted is not typed.** A pasted `/`, `!` or `@` is text (`Draft::typed_at`).
  Change `Input` only through `splice`, which vim's undo history follows, and send `draft()`, never `text()`, which
  holds a placeholder for a large paste.
- **A held line holds the rest until its work says it went well** (`held.rs`);
  saying nothing sends none of them. `SlashCommand::run` answers `Ok` for a refusal
  too, so a command whose only sign of success is a word calls `seen::done` here, or
  `FrontendServices::done` from another plugin, or the lines behind it come back. Work whose outcome lands later has to hold what is
  sent meanwhile: `Attended::ahead` and `Kind::ahead` say what a line that is held waits
  for, and the queue keeps that with the line, since nobody knows it any more once the
  hold is over. A hold for an answer (`Ahead::Answer`) also gives back what was sent since
  it was asked when it is a refusal (`give_back_since`).
  Whatever gives lines back says why (`App::give_back_after`, `give_back_because`), and
  says that work failed only when it did: `Ending::Unsaid` is no failure.
- **What waits is the session's list** (`queue.rs`), replaced whole at each
  `queue.changed`, because other terminals change it too. Never add to it or take from
  it here. A line sent from here has a `Ticket` and shows until the list or the turn has
  it, and the ticket has to be answered: `answered`, or `Attended::refuse`, which also
  gives the line back. A send path without either shows its line for ever or loses it.
- **An answered line is still the person's until a turn reads it** (`queue/taken.rs`). A
  turn can end with its message in no log, so an event that says what became of a message
  has to reach `Queue`, or the line comes back though it was read, or never does.
- **A queued message that is open in the prompt is nowhere else** (`app/editing.rs`):
  `take_queued` removed it. So each path that ends the edit, or the surface, sends it
  back or puts its words in the history. An unsent one stays in the session, because
  taking it cannot be undone.
- **A file is on a line in one of two ways.** One that was attached has a label in the text
  (`Draft::placed`), which is edited like a character and takes the file with it. One that an
  `@path` of a queued message named comes back without one (`Input::files`): only sending a message or clearing the field
  takes it away, so what replaces the text has to leave it.
- **What is sent and what is kept of a line are its `Draft::words`**, which leave the labels
  out. `mention::names` answers with places in those words, and whatever compares a line with
  what the session says of it, or puts it in the history, uses them too, never `Draft::text`.
- **A new send path calls `App::wire` once**, or what the line names is lost, and its files.
- **A `!` line is a tool block with `person` set.** `as_tool_event` maps `shell.*`
  onto the `tool.*` arms, so a change to one must hold for both. It is busy with
  no turn behind it: do not start the turn monitor for it.
- **Boxes are modal.** While the answer box, a grant request, a permission or owner
  question, the force-stop question or the one about leaving is up, `App::handle` gives
  it every key and `App::paste` keeps pastes out of the prompt, so nothing but the box
  decides what Ctrl+C does to the turn behind it. A new box needs a place in `Front`, and a
  `fixed` key that closes it. It also decides what the wheel does, in
  `App::wheel_box`. What a command shows is routed in `app/modal.rs` instead.
- **What covers what is said once**, in `App::stacked`. Keys, pastes, the wheel and `View::from`
  ask `App::front` or `App::drawn` and never look at a box themselves. The two differ while
  the transcript is read, since a question then waits with the keyboard not on it. `/diff`
  hides every question but the one about leaving, and says that one waits (`App::asks_behind`).
- **A box takes nothing typed before it was on screen** but what refuses it. Each goes
  by its `Standing`, which `App::settle` and `App::caught_up` drive: `seen` for a key
  that moves or edits, `settled` for one that grants, answers or ends something. A new
  box that a key can accept joins `App::standings`: a frame that did not show it starts its
  wait again, so the `Enter` that closed one box never answers the next. No held
  line is sent while a permission question is up.
- **A permission question always gets an answer.** Its box is gone before "always"
  is written to the config, so that task (`frontend/permission.rs`) answers even
  when the write fails: a question left open with no box holds its call for good.
- **Say what changed in the transcript.** `mark(from)` when blocks come, go or
  move, `touch(at)` for one changed in place, and `preserve(at)` before changing
  a settled block that leaves the view frozen. A miss shows stale rows.
- **A block is known by its number, not by its place** (`Blocks` in `app/blocks.rs`).
  Older pages come in front of what is loaded, so the first block is seldom number 0:
  a walk goes from `blocks.start()` to `blocks.end()`, and what is kept of a block is its
  number, never a distance from the first or the last one. A position in rows is moved
  along by `put_in_front` in `view/cache/front.rs`.
- **Only part of the log is loaded** (`app/older.rs`). Never count anything of the whole
  session from events: ask the session, or it is short until the first page is there. An
  event can go on with something whose start is not loaded. It then waits for the page that
  has it, so a new kind of event that goes on with an earlier one needs an arm in
  `Conversation::began_before`.
- **Lay out only what a window reads** (`view/cache.rs`, `view/scroll.rs`).
  Nothing may need the total row count, and anything a unit's rows depend on
  belongs in its `Key`.
- **The session runs on other threads.** A finished reply is on screen before
  its turn is over, and the session goes idle later still.
- **`/agents` and `/diff` are screens in the main loop, not modal ones**, because the
  agents and the session go on behind it. `agents/watch.rs` waits for what it
  needs, a key only returns `Action::Agents`, and what was asked goes on after it
  closes. It opens before the command is looked up; `/agents <anything>` is the
  agents plugin's.
- **An open agent is a second `App`**, drawn by `view::draw_agent`. Never call its
  `key` or `submit`: `/`, `!` and `@` are only text to an agent.
- **Leaving is asked, not done.** Set `App.leave`, and `answer_leaving` quits or asks
  while a turn, a command, an agent or a job is going. Only `App.quit` ends the
  loop, and a signal sets it directly. `leave` gives the terminal back before it
  waits for anything, then waits until every session is closed.
- **A session in a process of its own has `Activity::surfaces`**, and goes on without
  this one. To leave it running, call `App::parts` and never set `quit`: the loop
  first sees off what the person sent. `leave` then lets go of the session before it
  waits for a command, because only that ends the wait on a host that hangs.
- **After the terminal is given back, print with `say`** (`frontend.rs`), never
  `eprintln!`, which panics when the window is gone.
- **`answers` in `app.rs` splits `agent.report`** on the lines that
  `Delivery::answers` in `core/src/agents/mail.rs` writes. Change the two together.
- **A link travels as an underline colour** (`links.rs`), which `link` turns into
  OSC 8 after the frame is drawn. Anything drawn over the transcript without
  `Clear` must reset `underline_color`, or it inherits the link under it.
- **A key for a field passes `App::vim_key` first** (`app/vim.rs`). It takes the vim
  commands and hands back what the keymap should see, or nothing. Whatever else sends,
  clears or puts back a line calls `Input::start_over`, or the field stays in NORMAL. A field
  that is lent to an ask or to a message that is open gets the hands with `App::edit_with`.
- **A recording writes in the field it began in** (`dictation.rs`), and ends when that field is
  traded for another: call `Input::accept_dictation` first, so the words stay as they are shown.
- **A page says its title once**, and the path to what is open is on the edge of its box, drawn by
  `trail.rs` for every full page. No row repeats either.
- **What scrolls answers `Keymap::scroll`**, so the transcript's scroll keys work in it.
  A new list or page does too, naming its own context, whose keys come first.
- **SDK only.** Depend on `servo-agent-plugin-sdk` and no other workspace crate
  (`task deps:rule`), so code shared with the CLI is copied. Core owns what `!`
  runs ([ADR-0030](../../spec/adr/0030-person-run-shell-commands.md)).

## Keys are data

Every key is a row of `DEFS` in `keymap.rs`, and routing, hints and box edges all
read the one `Keymap`, so a moved key is taught and answered everywhere. To add
one:

Draw a key with `Key::caps` or `keymap::caps`, never as a literal `Ctrl+…`, so that
`tui.key_names` holds for it. `written.rs` finds the Markdown looks of the prompt field and of
sent messages. It only gives ranges of the text as typed and never changes a character.

1. Add the row to `DEFS`.
2. Handle its `KeyAction` in `App::perform`, or where its context has the keyboard.
3. Add it to the action table in
   `docs/content/latest/reference/configuration/keybinds.mdx`.

`Esc`, `Ctrl+C` and `fixed` actions cannot be rebound (`usable` in
`keymap_file.rs`): a person always needs a key that interrupts or denies.

## Files

- `opening.rs`: from the first frame until there is a session.
  `frontend.rs`: the loop after that, turning each `Action` into a session call.
  `calls.rs`: the calls that are out, and what each came to.
  `frontend/command.rs`: a slash command at work beside the loop.
  `frontend/placing.rs`: where a session belongs, and putting another one up.
  `frontend/queue.rs`: asking the session to give up, send, or drop what waits.
  `frontend/refused.rs`: the lines that no turn read, on their way back to the prompt.
  `surface.rs`: `Shared`, the terminal and the `FrontendServices` commands see.
  `surface/stopping.rs`: giving the terminal back while the process is stopped.
  `reader.rs`: the thread that reads the terminal, and has it wait.
- `joining.rs`: showing a session that exists already, for `opening.rs` and `placing.rs`.
- `app.rs`, `app/conversation.rs`: state, key routing, event folding.
  `app/blocks.rs`: the blocks and their numbers. `app/older.rs`: older pages of the log.
  `app/agent_steps.rs`: what an agent's events say of it, kept so a page can go in front.
  `app/modal.rs`: the list, question or page a command shows, and its keys.
  `view.rs`: draws a `View` of the app and decides nothing.
  `view/run.rs`: draws `servo run` on a terminal, in rows that scroll away instead of a screen.
- `commands.rs`: the slash commands that act on the terminal. `commands/order.rs`: the order of
  every built-in one in completion (`LISTED`, `OFFERED`) and in the topics of `/help`
  (`IN_TOPICS`), the `commands` plugin's included. A new command needs a place in each.
  `commands/testing.rs`: stand-ins for those, since the crate
  cannot link that plugin. `keybinds.rs`: the `/keybinds` screen, which `frontend.rs`
  opens by name, as it does `help.rs`, the `/help` screen. `help/topics.rs`: its topics. A command names its topic when it registers.
- Composer: `input.rs`, `input/vim.rs` (vim's commands, undo and register, knowing
  only the field), `app/vim.rs` (which field a key is for), `menu.rs` (completion),
  `files.rs` (the agents and files the session offers), `mention.rs` (where a line names something),
  `editor.rs` (`Ctrl+E`), `clipboard.rs` (`/copy`).
- `notify.rs`: whether the person is at the terminal, and what it is sent to tell them
  something. `frontend/notifying.rs`: what the session on screen has to tell.
- `elsewhere.rs`: what sessions that no terminal shows have to tell, asked of the host
  every five seconds.
- Attachments, a module in each layer: `attach.rs` (which files may be read, and reading
  them), `attach/paste.rs` (a paste that is paths), `attach/clipboard.rs` (the clipboard's
  tool), `app/attaching.rs` (the places held in the prompt) and `frontend/attaching.rs`
  (reading beside the loop, and an `@path` on its way out). The contract is
  `spec/tech/terminal-attachments.md`.
- `pictures.rs`: the images of sent messages, in kitty and Ghostty. A picture is cells of text
  until the frame is written, so whatever clears the screen calls `pictures::cleared`, or its
  cells stay empty.
- `held.rs`: lines sent ahead of the session. `seen.rs`: what a running command did.
- `queue.rs`: what waits in the session, as the dock shows it. `queue/taken.rs`: the lines
  that it took and no turn has read yet. `queue/fake.rs`: the queue of a fake session.
  `app/queue.rs`: a line on its way there and back. `app/editing.rs`: a message that
  waits, open in the prompt.
- Permissions, a module in each layer: `app/permission.rs` (the question, its queue
  and keys), `app/permission/glob.rs`, `app/permission/spell.rs`,
  `view/permission.rs` (the box) and `frontend/permission.rs` (answers, the mode).
  `/permissions` is in `plugins/commands/`. The contract is `spec/tech/permissions.md`.
- `app/grant.rs`: the local-port grant request, its queue and keys. It is drawn as
  the startup question, in `view.rs`.
- `aside.rs`: the sidebar an answer is shown in. `adornments.rs`: the prompt's edge pieces.
- `diff.rs`: the `/diff` screen. `diff/watch.rs` asks the session,
  `diff/comments.rs` keeps the comments on the lines of a file, and `diff/draw.rs` draws.
- `changed.rs`: changed lines as `/diff` and a page both draw them.
- `agents.rs`: the `/agents` screen, which has a `Pager` for its list and answers its own
  question. `agents/rows.rs`: the rows and details. `agents/start.rs`: starting a
  definition through the agents plugin's command. `agents/fake.rs`: a session whose agents, jobs
  and turn a test starts and ends. `leaving.rs`: the question before quitting.

## Testing

- Use `cargo nextest`: under plain `cargo test` a `commands` test that changes the
  working directory breaks others.
- `testing/e2e/tests/tui.rs` drives the real binary in a pty. Run
  `task test:e2e`, or build `servo` and `servo-fixture` first, since one package's
  tests do not rebuild them. Call `wait_until_idle` before quitting or typing a
  line a running turn would refuse.
