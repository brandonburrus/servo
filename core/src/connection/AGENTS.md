# AGENTS.md

Both ends of the session connection: how a surface in another process drives a
session. The contract is `spec/tech/protocols.md#session-connection`, the reasons are
`spec/tech/detached-sessions.md`, and the types are
`sdk/src/protocol/connection.rs`. Every session of a terminal is served by a host of its
own (`cli/src/host.rs`), and that is the one place that ships which opens a socket.

## How it fits

- `wire.rs` frames messages over any stream: `Reader` joins pieces, `Outbound` holds
  two lanes and is written by one `write_to`. `server.rs` has `Server` (one session, any
  number of clients), `Served` (one client's loop), and `Listener`, and `attendance.rs` who is
  there and what turns more away. `link.rs` is one
  client as a running slash command reaches it, `services.rs` the `FrontendServices` over
  it, and `state.rs` what surrounds the conversation. `agents.rs` reaches the session's
  agents, `permission.rs` checks and gives an answer to a permission question, and
  `completing.rs` finishes what a person types. `placing.rs` is where a session goes on,
  which is settled before its first message.
  `client.rs` is a surface's end, and `remote.rs` a session over it that a surface holds as
  it would one of its own process: `remote/log.rs` keeps the events of a session or an
  agent, `remote/agents.rs` the agents a surface has open, `remote/slash.rs` runs the
  host's slash commands, `remote/prompt.rs` has the status and the decorations, and
  `remote/interrupt.rs` interrupts messages that are still on their way.
- The session's side is not here. `Fanout::watch` (`core/src/events.rs`, `events/live.rs`)
  makes the moment `open` answers with, for an agent too (`AgentHandle::watch` in
  `core/src/agents.rs`), and `core/src/queue.rs` keeps the queue's list.

## Gotchas

- **A method is one row in the SDK's `methods!` table** and one arm in `Served::call`.
  The table gives both ends its name and answer type, and the schema snapshot
  (`task schema:check`) covers it. If its answer has to keep its place among the events,
  add it to `keeps_place` too.
- **A call about an agent is the session's method with `agent` beside it** (`ForAgent`),
  one row in the table's `agents` section and one arm in `Served::about`. `Served::call`
  looks for `agent` before anything else, for `hello` and `stop` too, and refuses it for a
  method without such an arm: a field that is not known is otherwise ignored, and the
  session would be messaged or stopped instead.
- **A command that completes its arguments runs plugin code for each key.** It is given
  services that read and do nothing else (`completing.rs`), and a panic in it is caught.
  What a surface may ask for and get is bounded there, not in the command.
- **Connect to a host with `Client::dial`, not `Client::connect`.** It checks the folder and
  the process at the other end before anything is sent. `connect` takes a path on trust, for
  a socket that the caller made itself.
- **A host that nobody needs ends itself through `Door::shut` only.** It decides inside the
  accept loop, with nobody taken in meanwhile, and a client is in `Attendance` from the
  moment it is accepted (`arriving`), not from its `hello`. It is a surface from the first thing it asks
  for after that, so one that gave up before is not taken for a lost terminal. To look at the count and then
  close loses whoever connects in between. The listener goes before anything else does, so that a late client is
  turned away at once instead of waiting in the backlog for an answer.
- **A `ui.warn` right before the ending is why the session ended** (`Served::ended`,
  `Life::Ended`). A surface that lets go of the session gets it as an error then, so
  nothing else may be said between the two.
- **`hello` and `stop` never change.** Two versions that agree on nothing else still
  use them.
- **Calls are polled once in arrival order, then concurrently.** That first poll is what
  keeps them in order, so nothing may be awaited before the session is asked. `send`
  and `steer` do have to, to keep a file, so they queue at `Served::turnstile` first, and
  `queue.send` does too, or it would pass them.
- **An interrupt must find the messages sent before it, and wait for none.** It goes
  behind the short ones (`Lane::PastLong`), and what it passes, or what still uploads its
  files, `remote/interrupt.rs` interrupts again right behind. Not when a turn runs: those
  messages wait behind it, and an interrupt leaves what waits alone. On the host it waits
  for `Served::turnstile` when no turn runs, since keeping a file is not on the wire.
- **A message from a client is handed over inside `steer::REMOTE`.** That is how the
  session knows to have it in the log before the answer, also when it does not have to
  wait. A new call that sends one needs the same.
- **A session can move to another one before its first message** (`placing.rs`). The two
  are two `Server`s in one process, and whatever a client still says to the first is done
  to the second. So a call that gives the session something to do, or changes it, takes
  the session from `Shared::turn` or `Shared::ready`, never from `Shared::session`: that
  waits while it is being settled. Take the turnstile first and the gate second, as `turn`
  does, or a later call of the client gets through ahead of an earlier one.
  Mark the row of such a call `changes` in the SDK's `methods!`: a test sends every one that is
  to a session that moved.
- **What both ends go by for a call stands in its row** (`CallFacts`): whether it changes the
  session, whether its answer keeps its place, and what it passes on its way.
- **Never wait in line for the gate to write.** A command and a setting hold it to read for as
  long as they take, which can be a turn, and whoever comes behind a writer that waits is stuck
  with it, an interrupt too. `settle` tries again and again instead, and a session with a turn
  stays without it.
- **What moves a session is undone when nobody wants it** (`Placing`, `Asker::is_gone`), in
  a task that outlives the client. The gate stays shut until that is done.
- **The first session does not end when it moved, for its surfaces.** `RemoteSession` reads
  the `ended` of one as nothing (`Life::Moved`), its events end when it is told to go, and
  `is_moved` says why. The host asks a client to go with `ui.switch` only while it runs no
  slash command, since a switch during one is what the command asks for (`HostSaid::Moved`
  and `HostSaid::Switch`).
- **A client reads on when it can no longer write.** The host's last answers are still in
  the stream when it has closed, and its caller waits for one of them.
- **A slash command runs in a task of its own** and outlives its client. It reaches the
  client only through `Link`, which answers "nobody" once the client has left. `reload`
  has a task of its own too, since it changes what every client is told. Other calls are
  dropped with the client. It can outlive the session too, so `Listener::serve` returns, and
  the process ends, only once no command is counted in `Attendance`.
- **`Activity::surfaces` in the host comes from `Closer::shown_by`.** It is how a slash
  command, which runs here, knows that a switch does not end the session.
- **Never answer `Malformed { id: None }`.** The other end's own refusal of an unreadable
  line arrives as that, and two ends that answered it would never stop.
- **A stream that ends without `activity.phase = ended` is a lost host.** `Served::ended`
  is the one place that says it, after the events have been given; `state` reads it as
  `working` until then. A session is over when its log is let go of, not when it is asked
  to end: a hook can take minutes in between.
- **Events wait in the session's stream, not in a lane**, so the ordered lane orders only
  what was pushed. `state` and each answer that keeps its place go through `Served::due`,
  which gives one only after the events made before it, and no more than there is room for.
  The answer to `open` gives no `state` with it, since the events after its moment follow it
  (`Then::Follow`). So `Seen::merge` finds the events of every turn that `state` names as the
  last, but for one: once a write to the log fails, a session tells no event ever again.
- **`Client` stops reading a host only while no call waits**, because the answer comes the
  same way as what the surface has not taken. With one waiting it drops pieces instead.
- **`RemoteSession` answers from what its one follower took.** A call returns only once
  everything the host said before the answer was taken (`call_in_place`), so nothing on it
  may answer from a reply alone when the events or `state` tell the same.
- **A slash command of the host is served inside the stand-in's own `run`**
  (`remote/slash.rs`). A surface judges a command by what is said during that call, such as
  whether the lines behind it go out, so what the host asks or prints meanwhile must not be
  given to the surface from any other task. The call itself is another task and holds the
  turn until the host has answered: a `run` that was dropped would otherwise leave a command
  going that the next one is refused for.
- **The text of a page's row blocks the thread that reads it**, for as long as the host
  takes. `PageDetail::text` is not async, so a surface reads it beside its loop.
- **A stand-in stays the same `Arc` while what it stands for does.** A surface looks at the
  list with its clock and puts it up again only when an entry is another one.
- **A session method that `RemoteSession` lacks falls back to the SDK's default**, which
  says "none" or refuses without a word. Add it there when a surface starts to use it.
- **The config is written after the session has taken an "always"**, never before
  (`resolve_permission_always`). Whether a question can still be answered, and whether the
  globs fit it, is decided at the session's desk (`core/src/session/owner.rs`) in one hold
  of its lock. An entry written ahead of that stays behind when a hook, an interrupt, or
  another client was first, and cannot be taken back: it may be the owner's own. A surface
  hands its own writer to the session, and `RemoteSession` drops it: the host writes.
- **Whatever asks the owner waits in `OwnerRequests::wait`** (`core/src/session/owner/waiting.rs`),
  which follows `Attendance` and `session.on_ask_detached`. A question that awaits its channel by
  itself waits for good once the last surface has gone. The host gives the session both
  (`Closer::attended_by`). Without them somebody always is there, as in a terminal's own process.
- **Text goes through `state::redacted` on its way out**, not where it is read: what is
  compared with the last `state` is as it was read. A new text in `state` that a person, a
  model, or a plugin wrote has to be added there.
- **Nothing says that an agent below an agent changed**, so the list is read again every
  500 ms, once for all clients, and after each call that changed one (`Shared::listed`). A
  client that reads `agents` can miss one that started a moment ago. `changes.views` lists
  them before it answers, because `/diff` looks for the agents' own copies right after it.
- **What a surface sends of its environment is lent, not kept.** `Served::lends` holds it in
  the session's `AttachedEnv` (`core/src/attached_env.rs`) for as long as the connection is
  there, so whatever ends one gives it back. A shell asks at each start of a command. Put a
  value in no log, error, or `Debug`: `SurfaceEnv` has its own `Debug` and `Deserialize`,
  because the derived ones repeat what they were given.
- **What cannot be written as JSON is a path that is not UTF-8.** `encode_*` returns an
  error for one rather than panicking.
- **An uploaded file is let go of by whoever gave it up.** The host drops the files of a
  message once it is answered. `Uploaded` (`remote/files.rs`) sends `attachment.release` for
  those of a message that never went. `Kept` has the bytes of what this surface queued, which
  is why only the surface that sent a file can take its message back.
