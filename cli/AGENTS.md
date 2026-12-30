# AGENTS.md

`servo-agent` is the composition root: the library entry point
(`servo_agent::run`), the `servo` binary, argument parsing, and the headless
runner. It is the only crate that links the core and the plugins together. What
each surface does is in `spec/tech/surfaces.md`.

## Rules

- **Verbs are one table.** Declare a new CLI verb first in `src/verbs.rs`, as one
  `Verb` with every column: name, aliases, page topic and text, parser, agent
  access, needs (trust policy, plugin set, async runtime, writes user config),
  the plugin it fronts, and the words and flags it takes. Parsing, `servo help`,
  the sub-command hints, the agent gate, the `-c` refusal, and shell completions
  all read that table, so keep no second list of verbs. The verb's parser and page
  stay in `src/args.rs`.
- **Shell completions read the `takes` column.** A flag added to a parser goes there
  as well, with what its value names. The tests in `src/completions/tests.rs` run
  every flag past every parser and fail when the two differ. Its description comes
  from the first statement of its row on the help page.
- **Alias families.** A verb that lists carries `ls` and `list`; one that removes a
  stored item carries `rm`, `remove`, and `delete`. Its help row and page name each
  alias. The tests in `src/verbs/tests.rs` fail otherwise, and want a sample
  command line for the new verb.
- **Slash sub-verbs are not in the table.** Add their spellings to the slash
  command's `details()` and to its own tests.
- **`-c` is passed, not ambient.** `Sources::from_process()` carries no
  command-line overrides, so a new config read that skips them silently ignores
  `-c`. Take `Invocation.overrides` and go through `app::sources_at`, or
  `app::sources_for` and `app::load` when the verb's needs say what to read.
- **Plugin sets come from `plugins::register`**, never `PluginSet::load*`
  directly. `src/plugins.rs` holds the build's plugin list, in load order.
- **A host is this program started as `servo-host`** (`src/host.rs`), a branch of
  `dispatch` that no verb, page, or flag names. Every session of a terminal has one, and
  `servo run --detach` starts one. What opens and closes the session of a terminal is
  `src/host/hosted.rs`; `run_in_process` is for tests alone.
- **What an app needs too does not go through `Manager`.** `src/host/library.rs` lists the
  sessions of a home and starts some, and `src/projects.rs` settles whether a project is
  trusted. `Manager` and the terminal use both.
- **`servo rpc` passes a session's messages on unread** (`src/rpc/passing.rs`). Do not decode one there to
  add a feature: only `state`, the answer to `place`, and `ui.switch` are read, because the handle follows the session.
  A new session call needs nothing here.
- **A host removes its file through `Manager::before_release`**, while it still has the
  session's lock. The next host of that session publishes as soon as the lock is free, so
  a file removed any later is that one's.
- **A host has no standard error once it is ready.** What must be seen after that goes
  over the connection, or to the diagnostic log.
- **A host has no child before it has left its login** (`src/login.rs`, joined in `serve`). On a
  Linux that ends the programs of who logs out it moves to the owner's service manager, and a
  child that it had by then would stay behind and end.
- **A host that starts for a run answers once the task is in the log** (`src/host/run.rs`).
  Until then its standard error is that of `servo run -d`, which has no limit on the wait:
  the owner may have to unlock the keychain. The key is read before anything is recorded
  (`assemble::ready`), so a run that cannot begin leaves none open in the log.
- **What a run holds its session to is taken back when the run ends**
  (`src/assemble/held.rs`). A new kind of term needs its place in `RunTerms`, in what a
  resume takes from the log, and in what is released. One that narrows the run and is in no
  log, as `--deny` is, also keeps `--approve always` out of it (`approving_while_open`).
- **A host says `running` before it does anything else** (`src/host/start.rs`). The time
  before that is the system's, which can take seconds over a program that it has not run
  yet, so work moved ahead of that line would escape the limit on a host's answer.
- **`Hosted` answers for the session, `Manager` for the terminal.** What the plugins of the
  terminal's own process would say (`SessionSurfaces`) is of no session, so commands,
  statuses, and decorations come from the `RemoteSession`. Only the commands marked
  `for_surface` stay the terminal's, first in the list, so that a name both have is its own.
- **Look for running sessions in the files of their hosts** (`src/sessions/running.rs`), never by
  asking each host: one that hangs would hold up everybody. A file can be written by any program
  of the owner, so connect only through `Client::dial`, which checks who listens, and signal only
  the process that it matched, after another look at the file (`src/sessions/stopping.rs`).
- **What a session came to is said in one place**, `src/sessions/waiting/ending.rs`, and from its
  log. `servo session wait` has to answer the same with its host, without it, and after a crash.
- **A session can end at any moment while it is opened** (`src/host/open.rs`). An error of a
  host that has ended is not an answer: look again, and join or start the next one.
- **A host stands in its session's folder, a terminal where it was started.** So what a
  command in a host does to its process's folder says nothing about the terminal's, which
  `Hosted::close` and `Hosted::leave` move out of one that is gone.
- **A host can have two sessions for a moment** (`src/host/moving.rs`), when the first message
  gets a worktree. The new one is published before anybody hears of it, and the main loop
  goes on with `Serving::next` only once the first is closed. All that a session is served
  with (socket, file, `Mover`) is its own, so closing the first takes nothing of the second.
- **Where the first message goes is asked over the connection** (`Hosted::before_first_send`),
  also by a terminal whose session went away without a word. `Hosted::close` leaves a session
  that was moved, and never stops it: its host goes on.
- **A host ends by itself in one place** (`src/host/staying.rs`), and through the door
  (`Listener::door`): shut it, look once more for a client or a message, and only then end.
  Whatever else would end a host has to go the same way, or it drops who arrives just then.
- **`Sessions::leave` with `EndReason::Completed` is a person who leaves on purpose**, and the
  session goes on. Any other reason is a terminal that was lost, where `session.on_disconnect`
  decides in the host. Every call to a host on the way out has a limit (`within` in
  `src/host/hosted.rs`), and one that passes it hangs up.
- **No test may show a real notification.** A host whose session nobody shows runs
  `osascript` or `notify-send` (`src/host/notify.rs`), so whatever starts one in a test puts
  stand-ins first on its `PATH`: `host::tests::scripted` here, and `harness::command_for` in
  `testing/e2e`.
- **A host ends after its owner is told** (`Serving::kept`). What the session ended with can
  come after the last look at it, and a program that is still starting ends with the host.
- **The first host is handed the terminal's walk** (`Manager::startup_walk`, `after_walk`).
  It says where trust files were and is good for that one start, so nothing here may keep it
  (core keeps a list for the next start, under a claim, in `core/src/trust/lists.rs`):
  a later open or reload in a host walks the project itself. What the terminal asks of the
  config in the same start is handed it too: whether a provider has to be set up
  (`walk_so_far`), and once what to call the models. A new config read in a start needs it as
  well, or a large project is walked again before the first prompt.
- **The build works with no frontend.** `cargo check -p servo-agent
  --no-default-features` must pass, so gate `tui` code by its feature.
- **Nobody hears a signal once a frontend has returned**, or a run is over. The handlers stay
  for the life of the process and are read by no one, so whatever `attend` and `run_task`
  then wait for goes through `see_out`, which says what it is and lets a signal end it.
- **A runtime that drives sessions is a `Driver`.** Dropping a runtime waits for its blocking
  pool, where a config write must be seen through. A read of the keychain is there too, and
  can wait for a person or another Servo for minutes, so a `Driver` gives those up.
- **Print with `style::say` on the way out**, never `eprintln!`, which panics when the
  window is gone, so the process ends with `101`.
