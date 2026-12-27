# AGENTS.md

`servo-agent-plugin-commands` (plugin id `commands`) is the slash commands that act on
a session or on the user's config, one file each. Those that act on the terminal, such
as `/theme`, are in `plugins/tui/src/commands.rs`.

- **No terminal here.** A process with no terminal links this crate to serve another
  surface, so a command says what it has to say through `FrontendServices` and reads the
  session through `SessionHandle`. It never assumes what draws the answer.
- **A command that did its work says so.** `run` answers `Ok` for a refusal too, so one whose
  only sign of success is a notice calls `services.done()`, and one that refused does not.
  Without it a surface gives back the lines a person sent behind the command.
- **Small helpers are copied from the terminal's crate** (`cell`, `running`, `plain`,
  `plain_feedback`, `say_warnings`, `install_surfaces`, `here`, and the hint for a busy
  session in `permissions.rs`), because a plugin links the SDK and nothing else of
  Servo's. A change to one is a change to its twin.
- **A new command is known to the terminal by name.** Give it a place in `LISTED` and
  `OFFERED` in `plugins/tui/src/commands.rs`, and a stand-in in
  `plugins/tui/src/commands/testing.rs`, whose tests hold the order of `/help`.
