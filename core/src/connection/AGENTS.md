# AGENTS.md

Both ends of the session connection: how a surface in another process drives a
session. The contract is `spec/tech/protocols.md#session-connection`, the reasons are
`spec/tech/detached-sessions.md`, and the types are
`sdk/src/protocol/connection.rs`. Nothing that ships opens a socket yet (`F136`): the
only hosts and clients are the tests and the end-to-end fixture, whose terminal runs each
session in a host (`cli/src/host.rs`).

## How it fits

- `wire.rs` frames messages over any stream: `Reader` joins pieces, `Outbound` holds
  two lanes and is written by one `write_to`. `server.rs` has `Server` (one session, any
  number of clients), `Served` (one client's loop), and `Listener`. `link.rs` is one
  client as a running slash command reaches it, `services.rs` the `FrontendServices` over
  it, and `state.rs` what surrounds the conversation. `client.rs` is a surface's end, and
  `remote.rs` a session over it that a surface holds as it would one of its own process.
- The session's side is not here. `Fanout::watch` (`core/src/events.rs`, `events/live.rs`)
  makes the moment `open` answers with, and `core/src/queue.rs` keeps the queue's list.

## Gotchas

- **A method is one row in the SDK's `methods!` table** and one arm in `Served::call`.
  The table gives both ends its name and answer type, and the schema snapshot
  (`task schema:check`) covers it. If its answer has to keep its place among the events,
  add it to `keeps_place` too.
- **`hello` and `stop` never change.** Two versions that agree on nothing else still
  use them.
- **Calls are polled once in arrival order, then concurrently.** That first poll is what
  keeps them in order, so nothing may be awaited before the session is asked. `send`
  and `steer` do have to, to keep a file, so they queue at `Served::turnstile` first, and
  `queue.send` does too, or it would pass them.
- **A message from a client is handed over inside `steer::REMOTE`.** That is how the
  session knows to have it in the log before the answer, also when it does not have to
  wait. A new call that sends one needs the same.
- **A slash command runs in a task of its own** and outlives its client. It reaches the
  client only through `Link`, which answers "nobody" once the client has left. `reload`
  has a task of its own too, since it changes what every client is told. Other calls are
  dropped with the client.
- **Never answer `Malformed { id: None }`.** The other end's own refusal of an unreadable
  line arrives as that, and two ends that answered it would never stop.
- **A stream that ends without `activity.phase = ended` is a lost host.** `Served::ended`
  is the one place that says it, after the events have been given; `state` reads it as
  `working` until then. A session is over when its log is let go of, not when it is asked
  to end: a hook can take minutes in between.
- **Events wait in the session's stream, not in a lane**, so the ordered lane orders only
  what was pushed. `state` and each answer that keeps its place go through `Served::due`,
  which gives one only after the events made before it, and no more than there is room for.
- **`Client` stops reading a host only while no call waits**, because the answer comes the
  same way as what the surface has not taken. With one waiting it drops pieces instead.
- **`RemoteSession` answers from what its one follower took.** A call returns only once
  everything the host said before the answer was taken (`call_in_place`), so nothing on it
  may answer from a reply alone when the events or `state` tell the same.
- **A session method that `RemoteSession` lacks falls back to the SDK's default**, which
  says "none" or refuses without a word. Add it there when a surface starts to use it.
- **What cannot be written as JSON is a path that is not UTF-8.** `encode_*` returns an
  error for one rather than panicking.
