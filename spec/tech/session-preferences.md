---
type: Technical Spec
title: Session preferences
description: "The planned source and timing readouts: how `/effort`, `/model`, `/config get`, and `/reload` say where a session's value comes from and when a change to it applies."
tags: [spec, tech, tui, config]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Session preferences

**Status**: Approved by the owner on 2026-12-24, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F94`: `S301`, `S302`) · **Decisions**: [ADR-0011](../adr/0011-config-shape-and-trust.md), [ADR-0017](../adr/0017-project-trust-store.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

A session's reasoning effort, model, and delivery can each come from a command, a flag, the
environment, a config file, or a default. Today `/effort` and `/model` print the value and not where
it came from, and `/reload` does not say which of them it moved. This design adds the source to each
answer and says when a change applies. It adds no command and no screen.

The owner approved the command wording, the `/effort clear` spelling, and the SDK fields below.
A change to one goes back to the owner before it is built.

## Values and sources

| Value | Set for one session with | Comes from config as | Read with |
|---|---|---|---|
| Reasoning effort | `/effort <level>`, `servo run --effort` | `providers.<name>.models.<id>.default_reasoning_effort` | `/effort` |
| Model | `/model <name>` | `model.default`, `SERVO_MODEL` | `/model` |
| Delivery of a line typed during a turn | Nothing. `Ctrl+Enter` inverts one line | `tui.submit_while_running` | `/config get tui.submit_while_running` |

- **Read-only means labelled.** A value that comes from config is shown with its key and its file,
  and the answer names `/config set` as the way to change it. Nothing edits config in place.
- **Delivery is shown only.** It stays a user config key that a session reads when it opens.
- **The host works out each source when it loads config**, at the start and on each `/reload`, so a
  readout reads no file. A file is named by its full path, as `/config set` prints it. A project
  file skipped as untrusted is never a source.

| Source | When | Phrase |
|---|---|---|
| `session` | A command or `servo run --effort` set it in this session, or a resume took it from the log | `for this session` |
| `config` | A key in a config file | `from <key> in <file>` |
| `override` | `-c <key>=<value>` | `from -c <key> on the command line` |
| `env` | A `SERVO_*` variable | `from <VARIABLE> in the environment` |
| `default` | The key's built-in default | `the default` |
| `model_default`, `no_control` | Effort only: the model has levels and nothing sets one, or it declares none | See `/effort` |
| `unknown` | The handle cannot say, as for a child session or an older host | Today's sentence, with no source |

## `/effort`

With no argument it answers without an idle session, as today. `<key>` is the model's
`default_reasoning_effort` key. An `override` is worded as `config` is, with its own phrase and with
no `/config set` clause.

| Source | Answer |
|---|---|
| `session` | `Reasoning effort is currently set to high for this session. This model supports: low, medium, high. Return to the configured level with /effort clear` |
| `config` | `Reasoning effort is currently set to medium, from <key> in <file>. This model supports: low, medium, high. Change it for this session with /effort <level>, or the default with /config set` |
| `model_default` | `No reasoning effort is set, so the model uses its own default. This model supports: low, medium, high. Set one for this session with /effort <level>` |
| `no_control` | `No reasoning effort is set. This model declares no reasoning levels`, as today |

- **`/effort <level>`** answers `The reasoning effort is now high for this session, from the next
  turn`.
- **`/effort clear`** is new. It calls `set_reasoning(None)`, which drops this session's level,
  forgets the one remembered for that provider and model, and commits the `reasoning.changed` with
  no level that [protocols](protocols.md#event-schema) already defines. It answers `This session's
  reasoning effort is cleared. It is now medium, from <key> in <file>, from the next turn`, or ends
  `The model uses its own default from the next turn` when config sets none.
- **With nothing to clear** it answers `This session sets no reasoning effort` and commits nothing.
  Mid-turn it is refused with the reminder a level gets today. `/thinking clear` is the same.
- **`clear` is the command's own word.** A level that a model named `clear` cannot be chosen here.

## `/model`

| Source | Answer |
|---|---|
| `session` | `Model is currently set to openai/gpt-5 for this session` |
| `config` | `Model is currently set to openai/gpt-5, from model.default in <file>` |
| `override`, `env` | The same, ending `from -c model.default on the command line` or `from SERVO_MODEL in the environment` |

- **The answer comes at any time**, also while a turn runs. Today even the bare `/model` is refused
  then. A name is still refused mid-turn.
- **Each answer ends with how to change it**: `. Change it for this session with /model
  <provider/model>`. A user config file adds `, or the default with /config set model.default`. A
  project file adds `, or edit that file`, since `/config` never writes one.
- **`/model <name>`** answers `The model is now <model> for this session, from the next turn`. When
  the switch moves the effort, it adds `Reasoning effort is now high, remembered for this model`,
  or the level with its config source, or that none is set.
- **The source becomes `session`** when `/model` switches, when the session is resumed, and when a
  reload finds that config no longer names the session's model. A session that a first prompt moves
  into a new worktree keeps the sources it had, though Servo opens it with the model named.
- **The picker.** [Provider setup](provider-setup.md#choosing-a-model) (`F103`) plans a picker for
  `/model` with no argument. When it is built, the picker shows this sentence above its list.

## Delivery and `/config get`

Today `/config get <key>` reads only the user file. It prints `<key> is set to <value>`, or `The user
config does not set <key>` for a key the file leaves out, even when a default is in force. For a key
that names one setting it now prints the value in force, in the form `/config set` reports in:

```
**tui.submit_while_running is steer**

- Source: the default
- Applies: next session
```

- **`Source`** is `the default`, the file, `-c on the command line`, or the variable. **`Applies`**
  is when a change to the key reaches a running `servo`, in the words `/config set` uses. A last
  line reads `Change it with /config set <key> <value>.`
- **A user file value that something outranks** adds `- User config: queue, outranked by -c`.
- **A session that opened with another value** adds `- This session: steer, until the next session`,
  for `tui.submit_while_running` only. Effort and model have their own commands.
- **A key with no value and no default** is titled `<key> is not set`. So is one whose default is a
  rule, such as `model.summarizer`, and its `Source` line then says the rule in the words the config
  reference uses. A key that names a block answers as today. `servo config get` is unchanged: it
  prints the user file's value, or exits 1.
- Delivery is user-only ([ADR-0017](../adr/0017-project-trust-store.md)), so no project file sets it.

## `/reload`

A reload reads config again and keeps the session's model and its own effort level, as today. After
`Reloaded config, plugins, and the system prompt` it now prints one line for each of the three values
whose configured value moved in that reload. When none moved it prints only that line, as today.

| Case | Line |
|---|---|
| Effort followed config | `Reasoning effort changed from medium to high, from <key> in <file>, from the next turn` |
| Effort set by the session | `Reasoning effort stays low for this session. The configured level is now high, and /effort clear returns to it` |
| Model | `Model stays openai/gpt-5 for this session. model.default is now <model> in <file> and applies to the next session` |
| Delivery | `Delivery stays steer. tui.submit_while_running is now queue in <file> and applies to the next session` |

- **`<key> in <file>` stands for the phrase of the new source**, so a key that was removed reads
  `now medium, the default` or `now openai/gpt-5, from SERVO_MODEL in the environment`. When config
  no longer sets a level the line ends `No level is configured now`.
- **A cleared level keeps its warning.** When the reloaded model no longer declares the session's
  level, today's warning is shown, and the first line of the table follows it with the new level.
  An absent level reads `the model's own default`.
- **`tui.bash_verbosity`, `tui.transcript_verbosity`, and `theme` are not compared.** They choose
  how much is drawn, which is on screen, and `/config set` already says when each applies.

## Resume, `servo run`, and other surfaces

- **A resumed session** reports its model as `for this session`, since a
  [resume](sessions.md#resume-and-recovery) takes the model from the log and not from config. Its
  effort is `for this session` when the log remembers a level for that provider and model.
- **`servo run --effort`** writes the session's own level, the one `/effort` writes, so a later
  resume reports it as `session`. So does the model of a `servo run -m`.
- **Over the [session connection](detached-sessions.md#the-connection)** the host loads config,
  works out each source, and runs the four commands. The client draws what they print.
  `state.model` carries both sources and `reload` answers with the changed values, so a surface with
  no slash commands shows the same facts. A file path is the host's.
- **Headless output does not change.** `servo run --json` and `servo session inspect` read the log,
  which already says what the session set. `servo doctor` reports each config layer.

## SDK additions

Every type is `#[non_exhaustive]`. A new field has a serde default, and a source an older peer does
not know reads as `unknown` (`#[serde(other)]`). A source is never written to the log, so no event
or record changes.

```rust
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ValueSource {
    #[default]
    Unknown,
    Session, Default, ModelDefault, NoControl,
    Config { key: String, file: String },
    Override { key: String }, Env { variable: String },
}
pub struct ReasoningInfo { /* effort, supported */ pub source: ValueSource }
pub struct ModelInfo { /* provider, model, api */ pub source: ValueSource }
pub struct ModelState { /* name, reasoning */ pub source: ValueSource }
pub struct ReloadReport { /* as today */ pub values: Vec<ValueChange> }
pub struct ValueChange {
    pub name: SessionValue,    // Model, ReasoningEffort, Delivery
    pub from: Option<String>,  // in force before the reload
    pub to: Option<String>,    // what config gives after it
    pub source: ValueSource,   // where `to` comes from
    pub applies: ValueApply,   // NextTurn, KeptBySession, NextSession
}
```

- `SessionDriver::model_info() -> Option<ModelInfo>` is new and defaults to `None`. `model()` stays.
- `ConfigAdmin::config_read(session, key) -> Result<ConfigReading>` is new, and `config_get` stays.
  `ConfigReading` has `key`, `value`, `source`, `apply` (a `ConfigApply`), `user_value` when
  something outranks the user file, and `in_session` when this session holds another value.

## Failure modes

| What happens | What Servo does |
|---|---|
| The file a source names was edited or removed since the last load | The answer names what was loaded. `/reload` reads it again |
| The handle cannot say, as a child session or an older host | The source is `unknown` and the answer is today's sentence |
| `/effort clear` or a level while a turn runs | Refused with the `Esc` reminder. Nothing changes |
| The log refuses `reasoning.changed` | The error is quoted and the level stays, as for `/effort <level>` today |
| A reload fails | No value line is printed. The session keeps everything, as today |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F94` (`S301`, `S302`).

| Area | Cases |
|---|---|
| `/effort` | Each of its five sources; a level says `from the next turn`; `clear` with a configured level, with none, with nothing to clear, and mid-turn; a level forgotten after `clear`, a model switch, and back |
| `/model` | Each of its four sources; mid-turn; a first prompt that moves to a worktree; a user file and a project file; a name says `from the next turn`; after a resume; a switch that restores, drops, and keeps the effort |
| `/config get` | Delivery from the default, the user file, and `-c`; an outranked user value; a session that opened with another value; a key with no default; a block; an unknown key |
| `/reload` | Nothing moved; each line of the table; a removed key, with a default, with a variable, and with nothing left; a cleared level with its warning; a moved verbosity key prints no line; a failed reload |
| Resume and `servo run` | A run with `--effort`, with `-m`, and with neither, each resumed in the terminal |
| Connection | `state.model` carries both sources; `reload` returns the values; an older peer reads `unknown` |

## Decisions

| Decision | Why |
|---|---|
| No new command or screen | The owner chose the existing commands. Each value already has one place where it is read |
| Delivery cannot be set for one session | The owner chose to show it only. `Ctrl+Enter` covers one line, and the key stays user-only |
| `--effort` reports as `session` | [Config](config.md#configuration) says the flag sets the same override `/effort` does |
| `/reload` never moves the model | `model.default` applies to the next session today. The line says so in place of changing the rule |
| A reload lists only what moved | A line on every reload for a session that used `/model` once would be noise |
| Sources are not recorded | A path or a variable describes one process. After a resume the log is the source |
| `servo config get` keeps its output | Scripts read its raw value and its exit code |

## Out of scope

- **Saving a level or model as the default from a picker**, and a source for a backup model. Both
  belong to provider setup (`F103`), and `ValueSource` can gain a variant then.
- **A source for `-m`.** Only `servo run` takes it today, and no terminal shows that run. Whichever comes
  first adds the source: `-m` on plain `servo` ([starting sessions](starting-sessions.md#choosing-at-the-start),
  `S770`), or attaching to a detached run (`S575`).
- **Applying `tui.submit_while_running` on `/reload`.** Its timing stays `next session`.
