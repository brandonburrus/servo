---
type: Technical Spec
title: Protocols
description: "Wire and log formats: the dispatcher protocol, the event schema, the session connection, and the external plugin protocol."
tags: [spec, tech, protocols]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T05:30:00Z" }
---

# Protocols

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0005](../adr/0005-process-per-session.md)

All wire types live in `servo-agent-protocol` (MIT), which `servo-agent-plugin-sdk` re-exports at its root and as `servo_agent_plugin_sdk::protocol`. JSON field names are `snake_case`. Ids are ULID strings unless noted. Timestamps are RFC 3339 UTC with millisecond precision.

## Dispatcher protocol

Carries hosted command invocations from the `servo` shim client, running inside a bash process, to the session that hosts the command, and the three things a `servo` process asks that session about itself.

- **Transport:** Unix domain socket at `SERVO_SOCKET`. One connection per request. JSON-RPC 2.0 messages, one per line (NDJSON, UTF-8, `\n`-terminated). The socket file is mode `0600`; if the mode cannot be set, the socket is removed and startup fails.
- **Limits:** at most 64 connections are served at once; a connection over the cap takes the place of the one that has gone longest without sending its request line, and is closed without a frame when all 64 have sent theirs. A connection has 5 seconds to send its request line before it is closed without a frame. Closing the session refuses new invocations and aborts the connection tasks still serving accepted connections.
- **Auth:** every request carries `token`, the value of `SERVO_TOKEN`. The token is compared in constant time from a small envelope before the rest of the request is decoded; a mismatch returns error `-32001` and closes the connection even if the rest of the line is malformed. Each `bash` call, background job, and command a person typed gets a token of its own, and what it starts holds that token, so an invocation is recorded and permitted as part of what started it ([permissions](permissions.md#how-a-command-is-decided)). A token authorizes every command the session exposes, and the one a person's `!` command got also says the caller is the person's while that command runs ([ADR-0074](../adr/0074-person-commands-and-learned-secrets.md)). One whose holder has ended still names it for the life of the session, and its invocations then belong to no call. The same goes for a connection from a process that does not descend from the one the holder started.
- **Client constraints:** the shim uses blocking std I/O only, so startup does not pay for an async runtime.
- **Shims:** a session installs one symlink per hosted command in `<session>/bin/`, each pointing at the `servo` binary, and prepends that directory to the shell's `PATH`. The binary is a shim only when `SERVO_SOCKET` is set and `argv[0]` resolves to an executable in the session's own `bin/`, the `PATH` entry spelled `<SERVO_SESSION_ID>/bin`, wherever it sits (a venv activation or a login shell puts directories ahead of it); `argv[0]`'s basename then names the command, and a command cannot take the program's own name. A renamed or symlinked install elsewhere runs the harness, not a shim. A name that another binary on the resolved `PATH` already answers to is printed as a startup warning, because inside the session the shim wins. The session also links the running binary into that directory under its own file name, so `servo` in a command is the build the session runs; that name is the program and never a shim, and every session has the link and the socket, one that hosts no command included. A hosted command that declares `Command::requires_owner` is installed only on an owner-capable session: an ownerless session (headless or child) has no shim for it, leaves it out of its prompt index and server catalog, and refuses a direct invocation as unknown.
- **`--help`:** `--help` and `-h` never reach the plugin. The server answers from the command's `CommandSpec::help` and exits 0, so a command cannot be broken by the one invocation every user tries first. Either flag right after a subcommand in `CommandSpec::subcommands` is answered the same way from that subcommand's help.

### `command.invoke` (client → server, request)

```json
{"jsonrpc":"2.0","id":1,"method":"command.invoke","params":{
  "token":"<hex>",
  "name":"hello",
  "argv":["world"],
  "cwd":"/Users/brandon/proj",
  "env":{"SERVO_SESSION_ID":"01J…"},
  "stdin_b64":null
}}
```

- `stdin_b64` is non-null only when the shim's stdin is not a TTY and not `/dev/null`. The shim reads it to EOF, capped at 8 MiB, which is also the server's cap; above it the shim refuses locally with exit 2 rather than growing the session's memory. A command that returns `Err` after reading stdin is answered `-32003`.
- `env` carries the caller's environment as the shim inherited it, including the `SERVO_*` variables the host added. The host is authoritative: `Server::invoke` filters it to `SERVO_*` names plus the command spec's `env_allowlist`, and the external-command runner applies the same allowlist again. Allowlist entries are validated at startup (`^[A-Za-z_][A-Za-z0-9_]*$`, unique, never `SERVO_*`). Values never appear in logs, events, or errors from the filter. A caller cannot grant itself a variable the command spec did not allow. The session wiring is the host's own: it sets `SERVO_SOCKET`, `SERVO_TOKEN`, `SERVO_SESSION_ID`, and `SERVO_BASH=1` on every invocation, over whatever the caller sent, except that `SERVO_TOKEN` stays the caller's, so what the command starts speaks for whoever invoked it. It leaves the marker off only for one that presents the running `!` command's token from a process that does not carry the marker ([ADR-0074](../adr/0074-person-commands-and-learned-secrets.md)); a caller's `SERVO_SESSION_ID`, `SERVO_HOME`, and `SERVO_CONFIG` are always dropped (and the caller's session id stays dropped when the dispatcher hosts no session), because an executor grants socket access to whatever `SERVO_SOCKET` names and a command cannot redirect the host's configuration. A caller-supplied `cwd` must be an absolute path to an existing directory; anything else is refused with `-32003` before the command is spawned.

### `command.output` (server → client, notification, 0..n)

```json
{"jsonrpc":"2.0","method":"command.output","params":{"stream":"stdout","data_b64":"aGVsbG8K"}}
```

`stream` is `stdout` or `stderr`. The shim writes the data to its own fd 1 or 2 as it arrives.

Output travels in frames of at most 64 KiB, one per write of that size, so a command that writes a large buffer does not need it all in one frame. No more than 4 MiB is queued for a shim that is not reading: past that the command's write waits, the way a process writing to a full pipe waits, so a command whose reader stopped cannot grow the session's memory without bound. A command waiting that way is failed with `BrokenPipe` when the connection closes, rather than waiting for room that will never be given back.

### Response (server → client)

```json
{"jsonrpc":"2.0","id":1,"result":{"exit_code":0}}
```

| Error code | Meaning | Shim behavior |
|---|---|---|
| `-32600` | Not a request this protocol defines | stderr message, exit 1 |
| `-32001` | Bad token | stderr `servo: the session token does not match`, exit 126 |
| `-32002` | Unknown command | stderr ``servo: `<name>` is not a command this session hosts``, exit 127 |
| `-32003` | Command failed (plugin `Err`, a panic, or the call that invoked it was interrupted), or the session could not do what a request about it asked | stderr message, exit 1 |
| `-32004` | Session closing | stderr message, exit 75 |

An invocation the owner's permissions refuse is `-32003` with the reason.

The shim prints the server's message on one line, prefixed `servo: `, the way a command reports its own failure. Output already streamed stays streamed: a refusal is not a rollback.

If the connection fails (socket missing), the shim prints `servo: session not reachable (SERVO_SOCKET=…)` and exits 69.

### Requests about the session (client → server)

A `servo` process inside a session asks these of it. No command runs, the answer is one response with no output frames, and a session that is closing answers `-32004`.

```json
{"jsonrpc":"2.0","id":1,"method":"session.rename","params":{"token":"<hex>","title":"parser rewrite"}}
{"jsonrpc":"2.0","id":1,"result":{"title":"parser rewrite"}}
```

`session.rename` and `permissions.inherit` are answered for the token of a call that is running, and `session.rename` also for the session's own. `session.rename` names the session the way `/rename` does: the title is redacted, trimmed, and cut to 60 characters, and the result is the title as stored. The session holds its own lock, so this is the only way it is named from inside (`servo session rename --current`, which reports a failure as its own and exits 2).

```json
{"jsonrpc":"2.0","id":1,"method":"secret.resolved","params":{"token":"<hex>","name":"provider/openai"}}
{"jsonrpc":"2.0","id":1,"result":{}}
```

`secret.resolved` carries a secret's name and never its value: the session reads it from its own secret store, which makes the value one its redactor knows, in streams already open too. Only the running `!` command's token is answered, and only from a process that command started, because a learned value can be tested against: anything else gets `-32003`, as do a name no store holds, a store failure, and a session that redacts nothing. `servo secret get` sends it before it writes a value and writes nothing on an error, a socket that is gone or refuses the connection included, nor when the secret changed while the session was reading it.

`permissions.inherit` carries only the token. A `servo run` started inside a session sends it and reads back what decides the calling session's commands: its mode, entries, answers, whether the read-only list is on, and whether the session is read-only ([permissions](permissions.md#headless-runs)). It is private to Servo and carries no stability promise.

## Event schema

Events form the persisted log (`events.jsonl`) and the live broadcast. **Committed** events are persisted. **Transient** events (deltas) are broadcast only. Every event carries `type`. A committed one also carries `seq` (starts at 1, gap-free) and `ts`, which the SDK holds together as `Event::stamp` and reads through `seq()` and `ts()`; a line with no `ts` loads with an empty time. The SDK keeps the two vocabularies apart as `CommittedPayload` and `TransientPayload`: `Event::committed` accepts only the former and `Event::transient` only the latter, while `EventPayload` is the flat wire union (plus `Unknown`) that decodes either kind and serializes unchanged, so the JSON shape does not move.

Every log's `session.created` names its `schema_version` and the `servo_version` that wrote it, and `session.resumed` repeats `schema_version` so a resumed run's `--json` stream starts with the version too. The current schema is version 19; versions 1 through 18 stay readable through upgrades on read (`warning` becomes `session.warning`, a warning record with no stored `hint` reads as a remark, a child spec's `tools: false` becomes `no_tools`, `raw_blob` reads as `reply_blob`, and a pre-v3 `model.response` with `text`, `reasoning`, and `tool_calls` is upgraded to ordered `blocks`). Schema v3 logs keep their inline `message_ids` and `reply_blob` and are read as written; schema v4 replaces `message_ids` with a count and rolling hash and records the parsed-reply hash instead of storing the reply twice. Schema v5 adds the `agent.*` events and changes nothing about how a v4 log reads. Schema v6 adds the `permission.*` events, `run.result`, and `detail.guarded`, and changes nothing about how a v5 log reads. Schema v7 adds `message.queued`, `message.withdrawn`, `outside.message`, and the `queue_id` of a `user.message`, and changes nothing about how a v6 log reads: it has its own number because an older Servo would open the session and leave its waiting messages out without a word. Schema v8 adds `thinking.dropped` and the `native` value of `reasoning_field`, which a v7 reader cannot parse, and changes nothing about how a v7 log reads. Schema v10 adds `agent.directed`, `agent.directions`, and the `quiet` of a `developer.message`, and changes nothing about how a v9 log reads. Schema v11 adds `hook.context`, a message that an older Servo would leave out of the conversation without a word, and `model.unfinished` with the `cache_ttl` of a `model.side_request`, an estimate that it would leave out of what a limit counts. It changes nothing about how a v10 log reads. Schema v12 adds the `grant.*` events, a question about a local port a job may listen on and its answer, and changes nothing about how a v11 log reads. Schema v13 adds the cause `start` of a permission question, the wake of a [workflow](workflows.md), and the `step` of an agent, whose end an older Servo would report to the session, and changes nothing about how a v12 log reads. Schema v14 adds the grants of the [browser](browser.md#which-sites) for a site, a script, and files, which a v13 reader cannot parse, and changes nothing about how a v13 log reads. Schema v15 adds the grant of a download, which a v14 reader cannot parse, and changes nothing about how a v14 log reads. Schema v16 adds the `program` of an agent that is [another program](program-agents.md), which an older Servo would take for a session that is missing, and changes nothing about how a v15 log reads. Schema v17 adds `question.answered`, a message that an older Servo would leave out of the conversation without a word, and the outcome `withdrawn`, which a v16 reader cannot parse. It changes nothing about how a v16 log reads. Schema v18 adds `project.held` and `project.released`, which an older Servo would pass over and so resume a session in plan mode with the project open. It also covers `session.held` and `session.released`, without which the limits that came with another session's message would be gone. It changes nothing about how a v17 log reads. Schema v19 adds `pictures.shown`, whose files an older Servo would not count as used and so leave out of a fork. It changes nothing about how a v18 log reads. Whole-log readers gate on the `session.created` header before decoding records, and on each `session.resumed` as they reach it, since a newer Servo that went on with an older session wrote what follows: a schema version newer than this build reports the log as written by a newer Servo, naming the schema version and writer, and the CLI's hint says to upgrade; a schema version older than the minimum this build reads is corrupt. Within a supported schema, unknown fields are additive, and an unknown event type is preserved as `Unknown { type, raw }` whose raw object is kept and which folds ignore. A fork copies untouched records byte-for-byte, so fields this build does not model survive it. The gate applies to every complete record, while a torn tail is left alone. The JSON Schema of every root wire type is derived behind the SDK's `schema` feature and held to a committed snapshot in CI (`task schema:check`).

| type | Committed | Fields |
|---|---|---|
| `session.created` | yes | `schema_version` (19), `session_id`, `parent_id?`, `depth` (0 for a session a person started), `cwd`, `model`, `provider`, `api`, `executor`, `servo_version`, `plugins` [`{id, version}`], `system_prompt_sha256`, `system_prompt_blob`, `system_prompt_layout?`, `reasoning_effort?`, `handed_off_from?` (the session that wrote its first message, for a [handoff](handoff.md)), `forked_from?` {`session_id`, `turn`, `seq`, `first?` (where a fork of a fork began), `workspace?` {`source`, `worktree?`, `branch?`, `start?`, `files`}}, `source?`, `chat?`, `purpose?`. `reasoning_effort` is the stored override this run started with (from a flag or a change before the first turn), absent when the model's configured default or no control applies. `forked_from` is present only in a fork: the session it was copied from, the turn it ends on (counted from 1), the `seq` of the last record it copied, and where it works: the folder of its source, the root, branch, and first commit of its own worktree, and `files`, which is `now` or `here` ([fork worktrees](fork-worktrees.md#records)); every other field is the source's ([sessions](sessions.md#forks)). `source` is what started it: `app`, `terminal`, `run`, or `automation`, `chat` marks [a session in a folder of its own](rpc.md#about-sessions), and `purpose` is [what a plugin opened it for](plugin-system.md), which a fork does not take over |
| `session.resumed` | yes | `schema_version` (19), `recovered_events`, `dropped_bytes`, `servo_version`, `system_prompt_sha256`, `system_prompt_blob`, `system_prompt_layout?`, `model?`, `provider?`, `reasoning_effort?`, `executor?`. The prompt is the one the session goes on with. `executor` is absent in a log from before it was kept. `model` and `provider` are present only when this run differs from the one the log recorded, which is what `-m` on a resume does. `reasoning_effort` is present only when this run passes `--effort`/`--thinking` with a level that differs from the stored override, or from what the log remembers for the provider and model it runs; absent leaves the recorded override in place (or leaves it cleared when the current model does not support it). |
| `session.reloaded` | yes | `system_prompt_sha256`, `system_prompt_blob` (the prompt the session goes on with, which is mostly the one it had), `system_prompt_layout?`, `plugins` [`{id, version}`], `api?`, `executor?` (the encoder and executor in force from here on; a fold and `meta.json` take them), `reasoning_effort_cleared?` (true when the reload withdrew the effort override; absent means it stands). Committed after an explicit `/reload` succeeds, once the session has a `session.created`; never written for a session that has not started. |
| `prompt.renewed` | yes | `system_prompt_sha256`, `system_prompt_blob`, `system_prompt_layout` {`cwd`, `sections` [{`id`, `start`, `end`}], `parts` [`PromptPart`]}. The prompt was [written anew](agent-loop.md#a-prompt-that-changes) between two requests. A `PromptPart` is {`block`, `kind?`, `name`, `hash?`}: the contribution, what the entry is (absent for the block itself), its name, and the first 16 hex digits of its text's sha256, or `entries` for a block told apart by its entries. A layout is on the other session records only when no earlier record has it for that prompt. |
| `model.changed` | yes | `provider`, `model`, `api`, `reason?`, `from?`, `error_kind?`. A switch mid-session: the last one in the log is the model the session is on, and a resume starts on the last one without `reason: "backup"`. The other fields are those of a [backup model](provider-setup.md#records). |
| `model.backup_skipped` | yes | `provider`, `model`, `reason`. A [backup model](provider-setup.md#backup-models) that could not take over, and why. |
| `reasoning.changed` | yes | `reasoning_effort?`. The session's stored reasoning effort override changed between turns: a level sets it, and an absent field clears it to the model's default (or no control). Committed when a frontend changes or clears the override, when a model switch restores the target model's remembered level or falls back to its default when the target has no remembered level or does not declare it, or when a resume clears an unsupported override (a `/reload` says so on `session.reloaded` instead). A switch or resume that drops a remembered level the model no longer declares also commits it, even with no override in force. Levels chosen on more than one model before the first turn follow `session.created` as `model.changed` and `reasoning.changed` pairs that end on the model in use, since `session.created` holds only one. Selecting a level never changes the transcript. The event applies to the model in force at that point in the log, so replaying `session.created`, `session.resumed`, `session.reloaded`, `model.changed`, and `reasoning.changed` reconstructs each provider/model's remembered level. |
| `session.read_only` | yes | No fields. The session may not write to its project, from here on: `--read-only`, or a definition that is `read_only` ([starting sessions](starting-sessions.md#--read-only)). Committed once, after `session.created` or on the resume that adds it, whether or not the executor can enforce it. A fork does not take it over, and an agent has the same in its own record. |
| `project.held` | yes | `plugin`, `why` (what a refused write says), `places` (where the model is told to write instead), `enforced`, `folders` (the ignored ones that stay writable). The model's commands can't change the project from here on ([plans](plans.md#what-can-be-written)). |
| `project.released` | yes | `plugin`. They can again. |
| `session.only_command` | yes | `command`. The one command that the model can run, from here on ([a session with one command](permissions.md#a-session-with-one-command)). Committed once, after `session.created`. A fork does not take it over. |
| `session.renamed` | yes | `title`, `generated?`. The session was named: by a person (`/rename`, `servo session rename`), or with `generated: true` by the summarizer from the first message (`session.auto_title`). The title is the latest name a person gave, else the latest generated one, else the first line of the first message, so a generated name never replaces a person's, whichever landed first. The title is stored as it is shown: trimmed, one line with no control character, and cut to 60 characters with a trailing ellipsis. It is not conversation: it does not date the session. |
| `session.moved` | yes | `from`, `to`: absolute folders, `fork?`. A closed session was given another folder ([moving a session](starting-sessions.md#moving-a-session)), or a fork was made in a worktree of its own, and then `fork` is the `workspace` of its `forked_from`. Its folder is the `to` of the last one, else that of `session.created`, which is never rewritten. It does not date the session |
| `fork.taken` | yes | `snapshot`, `to`, `files`. What was new in the worktree of this fork went into the checkout at `to`, uncommitted ([bringing work back](fork-worktrees.md#bringing-work-back)). It does not date the session |
| `fork.untaken` | yes | `snapshot`. The last take that stood was reversed. It does not date the session |
| `user.message` | yes | `msg_id`, `content` [ContentPart], `steered?`, `queue_id?`, `typed?`, `drafted?` (a [handoff](handoff.md#writing-the-message) that a model wrote; only `typed` is then the owner's word), `keyed?` [{`start`, `end`}]. `typed` is what the owner typed, before hooks and expansion, absent when that is all the content is or nobody typed it ([auto permissions](auto-permissions.md#what-the-reviewer-sees)). `keyed` has the byte ranges of `typed`, or of the text without it, that came from the keyboard or Servo's own [voice input](voice.md), and only they prove that the words are the owner's ([reflection](reflection.md#what-counts-as-evidence)). `queue_id` names the message when a `message.queued` had it in the log before it was read. This one record then says both that it was read and that it no longer waits, so a crash cannot leave a message to be sent twice. `steered` is `true` for a message delivered into a turn that was already running (`F88`) and absent for the one that opens a turn, so a log written before steering reads as it always did. A steered message is committed between rounds, after the results of the reply's calls and before the next `model.request`, and sits inside its turn between that turn's `turn.started` and `turn.finished`. |
| `outside.message` | yes | `msg_id`, `content` [ContentPart], `from`, `steered?`, `queue_id?`. Text that came [from somewhere else](detached-sessions.md#sending-from-a-script) than the owner, in place of a `user.message`. `content` is what the model reads: a notice that names `from` and says that it is not the owner's, a line with a random token, the attached files, the text, and a last line with the token. `outside_words` finds what is between the two lines. The other fields are as in `user.message`. |
| `steer.refused` | yes | `turn_id`. A steered input was refused before it committed: by a `user_message` hook, or because a skill it names could not be loaded. The surface removes that input from its steering dock; what was typed behind it stays for the session to run. |
| `message.queued` | yes | `queue_id`, `text`, `attachments?` [ContentPart], `steering?`, `front?`, `expand?` [{`start`, `end`}], `typed?`, `keyed?`, `from?`, `reader?`, `excerpts?` [{`path`, `first`, `last`, `text`, `old?`}], `beside?` [{`from`, `text`}]. A message a person sent has to wait: for a turn of its own, or with `steering: true` in the inbox of the turn that is running. `front: true` put it ahead of the queue. One that arrives over a [connection](#session-connection) has this record in an idle session too, because its sender is told that it is safe. One that starts its turn at once in the session's own process has none, so a headless run's stream has no such record. Whoever sent it is answered only after the record is written, and gets an error if the log did not take it. `text` is as typed, before any hook, and redacted; `attachments` cite the stored files. `expand` has the byte ranges of `text` in which the person named a file or a skill, moved to where the names are once `text` is redacted. What they hold is not in this record: the session reads it [when the turn starts](sessions.md#names-in-a-message). `typed` is the line the owner typed when a command such as a skill's made `text` differ from it, and goes on to the `user.message`. `from` names where it came from when it is not the owner's, and what reads it is then an `outside.message`. `beside` is what came with the owner's words and is not theirs, such as what a page says about [what they marked](canvases.md#notes): each is an `outside.message` right after the `user.message`. IDs are `queue_<n>` and count up through the whole log, so none is given twice, unless the sender named the message with a [`send_id`](rpc.md#what-the-session-connection-gains): then that is the ID, and `reader` is the turn that was to read it, which a repeat is answered with. A second record with the same `queue_id` moves the message: one [left from before](sessions.md#messages-that-wait) that was sent behind a turn. |
| `message.withdrawn` | yes | `queue_id`, `why` (`taken`\|`dropped`\|`refused`\|`interrupted`). The message will not be read. A person took it back or dropped it, or a [fork](sessions.md#forks) left it out (`dropped`); a `user_message` or `turn_start` hook, or a skill it names that could not be loaded, refused it; or the owner interrupted its turn before the message was recorded. A session that ends writes none, and what still waited then is not sent when it is opened again. |
| `developer.message` | yes | `msg_id`, `content` (text), `trigger?` (`WakeTrigger`), `steered?`, `quiet?` (only the model needs it, so a surface shows no line), `prompt_changes?` [`PromptPart`] (what it says [differs from the system prompt](agent-loop.md#a-prompt-that-changes); a part with no `hash` is gone). A harness-authored message, never the person's input. The model reads it in the developer role on `chat_completions` and `responses`, and as marked user text on the other built-in APIs. It starts a turn like `user.message`, or with `steered: true` reaches one that is running, as the notice that agents ended does; either way it skips user hooks, attachments, mention and skill parsing, and title derivation; its content is redacted like a user message. `trigger` is absent for a plain developer message. The kinds are `{kind:"background_jobs", count}`, set when a [wake](wakes.md) fires, `{kind:"agents", count}`, set when agents ended, and `{kind:"wake_time", count}`, set when the time of a wake was up with `count` jobs still running, and `{kind:"job_output", job}`, set when job `job` printed the text a wake waited for, and `{kind:"plugin", plugin, cause, asked?}`, set when a plugin started the turn, with what the owner [asked for](auto-permissions.md#a-button-or-command) if their click or command did; the terminal renders the wake note from it; the field is metadata for surfaces and does not change the fold. Unknown kinds remain readable. |
| `agent.report` | yes | `msg_id`, `content` (text), `agents` [{`id`, `child_id?`, `turn?`}]. What agents answered, read right after the `developer.message` that says they ended. An answer has been delivered exactly when a record like this names the agent. It runs no user hooks, names no session, and is never the owner speaking. |
| `turn.started` | yes | `turn_id` |
| `steering.requeued` | no | `from_turn`, `turn_id`. Input steered into `from_turn` was not read before that turn ended and now opens `turn_id` as the next turn. Broadcast when the task decides the move, before the new turn's `user.message`; the committed opening message is what a replay sees. |
| `model.request` | yes | `turn_id`, `req_id`, `attempt`, `provider`, `api`, `encoder_version`, `model`, `message_count`, `message_ids_hash`, `context_policy?`, `context_edits?`, `messages_blob?`, `tools_blob?`, `params` (object), `reasoning_effort?`, `cache_markers?`, `cache_ttl?`, `shared_prompt?`, `cache_key?`, `max_output_tokens?`, `thinking_digest?`, `dialect?`, `system_prompt_sha256`, `body_sha256`, `body_len`. Schema v4 records how many identified messages the transcript held and a rolling hash of their ids rather than the full id list; `context_policy` names the policy that shaped the view and `context_edits` counts the edits in force. Older logs keep `message_ids`. `reasoning_effort` is the post-hook canonical effort the round asked for, present when one is in force. `cache_markers` is true, and otherwise absent, when the encoder marked the request for the provider's prompt cache; the markers themselves are in the wire bytes only and are never stored. `cache_ttl` (`5m` or `1h`) is the lifetime the request asked for, from the config or [the session's choice](provider-apis.md#messages). `shared_prompt` is how many bytes of the system prompt were marked apart, because sessions in other folders send them too; a marked request has it when the prompt names its folder in a block of its own. `max_output_tokens` is the model's output limit, recorded for an API that requires one. `cache_key` is the ID the endpoint finds the conversation's prompt cache by, recorded for `responses` only: the session's own, or that of the session it was forked from or started by. `thinking_digest` is a SHA-256 over what the request sent, recorded for `messages` only: a later request sends a reply's thinking back only when everything before that reply still has the digest of the request that produced it ([provider APIs](provider-apis.md#on-messages-nothing-before-it-may-change)). `dialect` is the encoder's resolved capabilities, `{system_role, reasoning_echo, strict_tools}`, written whole when any member is off its default (`system`, `undeclared`, `false`) and omitted when all are at it, plus `google_response_format`, written only when it is true ([provider APIs](provider-apis.md#generate_content)), so a request that sets none of them is recorded as it is today and a replay encodes the same bytes without reading config or the models.dev cache ([ADR-0041](../adr/0041-capabilities-are-declared-or-read-from-the-catalog.md)). The typed request knobs other than `strict_tools` are recorded in `params` under their `chat_completions` names, whatever the API. |
| `model.delta` | no | `req_id`, `block?` (which block of the reply the text or reasoning belongs to, when the provider says), `reasoning?`, `text?`, `tool_call_delta?` {`index`, `id?`, `name?`, `arguments?`}, `opaque?` (provider metadata for the chunk, returned untouched on a later request) |
| `model.retry` | yes | `req_id`, `attempt` (the one that failed, from 1), `max_attempts?`, `error_kind`, `status?`, `retry_in_ms`, `message?`. `message` is why the attempt failed, in the words `model.error` uses and redacted the same way. It and `max_attempts` are absent on a log written before [ADR-0096](../adr/0096-a-wait-past-every-retry-is-not-retried.md) |
| `thinking.dropped` | yes | `req_id`, `through` (a `msg_id`). The provider refused the thinking that `req_id` sent back. No later request sends the thinking of any reply up to and including `through`. It is committed before the request is sent again, so a resume decides the same way. |
| `model.response` | yes | `req_id`, `msg_id`, `blocks` [`AssistantBlock`], `reasoning_details?`, `reasoning_field?`, `served?`, `thought_ms?`, `finish_reason`, `usage` {`input_tokens`, `output_tokens`, `reasoning_tokens?`, `cached_tokens?`, `cache_write_tokens?`, `charged_nano_usd?`}, `latency_ms`, `reply_sha256?`, `reply_blob?`, `interrupted` (bool). Schema v4 records the parsed reply's SHA-256 and leaves `reply_blob` absent; older logs keep the blob reference. |

`usage.input_tokens` is the whole prompt. `cached_tokens` (read from the provider's prompt cache) and `cache_write_tokens` (written into it) are parts of it, never added to it, and absent when the provider reports none: a zero is a report, a missing field is not. `chat_completions` reads `prompt_tokens_details.cached_tokens` and `.cache_write_tokens` (OpenAI, OpenRouter), `prompt_cache_hit_tokens` (DeepSeek), and `cache_creation_input_tokens` (Anthropic through LiteLLM), the nested form winning where an endpoint sends both. `messages` reads `cache_read_input_tokens` and `cache_creation_input_tokens`, and `responses` reads `input_tokens_details.cached_tokens` and `.cache_write_tokens`. `generate_content` reads `cachedContentTokenCount` and `interactions` reads `total_cached_tokens`, and neither reports writes. `servo usage` and the budget's cost price the two counts at their own rates (`F118`/`S468`), and treat a missing field as no cache use and a zero as a miss. `charged_nano_usd` is what the provider says it charged for the reply, in billionths of a US dollar, and is the cost whatever the token counts come to. Only `copilot` states one ([GitHub Copilot](copilot.md#cost)).

`model.response.blocks` is the ordered assistant reply: `AssistantBlock` values of `{"type":"text","text","opaque?"}`, `{"type":"reasoning","text","opaque?"}`, and `{"type":"tool_call","call_id","name","arguments_raw","opaque?"}`, where `opaque` carries provider metadata (a signature or encrypted reasoning payload) verbatim. Schema v4 does not store a parsed-reply blob: `reply_sha256` hashes the canonical parsed-reply JSON (the inline blocks, `reasoning_details` and `reasoning_field` when present, effective `finish_reason`, and `usage`). Schema v1 through v3 used `reply_blob` (originally `raw_blob`, kept as an alias) for the same parsed reply, not provider wire bytes; the parsed-reply shape and verification rules are in [sessions](sessions.md). A pre-v3 response with `text`, `reasoning`, and `tool_calls` reads as reasoning, text, and tool-call blocks in that order.

`usage.reasoning_tokens` (`S417`) is the tokens the model spent thinking, read from `completion_tokens_details.reasoning_tokens` on `chat_completions`, `output_tokens_details.thinking_tokens` on `messages`, `output_tokens_details.reasoning_tokens` on `responses`, `thoughtsTokenCount` on `generate_content`, and `total_thought_tokens` on `interactions`. It is part of `output_tokens`, never added to it, and absent when the endpoint reports none. `served` (`S420`) is `{model?, system_fingerprint?, service_tier?, routed?}` as the endpoint answered, absent when it said none of them. `routed` is `{router, models}`: what a person calls the router that was asked, such as `Fusion`, and the ids of the models it used, each once, in the order they were first used. A reply with it states no `model`, because none of them is a surprise to warn about. These names, the `finish_reason`, and the `api_error` fields are the endpoint's own strings: the decoder strips control characters and bidirectional controls from them and keeps at most 256 characters, the same for a stream and a whole body, and the session redacts `served` and `finish_reason` as it does the reply's text, in the event, the hashed parsed reply, and the warnings made from them. `reasoning_details` is the endpoint's structured reasoning array, kept verbatim so a later request can echo it in the same shape; like `reasoning`, it is carried only when the reply had some. `reasoning_field` is `"reasoning"` when all of `reasoning` arrived under that spelling, `"native"` when it came from a built-in API other than `chat_completions`, and absent otherwise, so a log written before it existed reads as `reasoning_content`; it decides what an undeclared echo sends back ([providers](providers.md)). A reply that ended in a refusal (`S418`) records the refusal text in a `text` block and `finish_reason` `refusal`. `served` is an event fact only: it is not part of the transcript a resume replays. All three new fields are skipped when absent, so an older log reads and a reply that has none serializes as it does today.

`error_kind` gains `quota` and `context_length` (`S419`). `quota` is a permanent failure such as a 429 or a 402 whose envelope says `insufficient_quota`, which is never retried. `context_length` is a request the model's window rejected (`context_length_exceeded`), which arrives as a 400 and is not retried. The status error behind a failed request carries the response's `{error:{type?, code?, param?}}` envelope as `api_error` (`code` is a string or a number on the wire), which decides the two kinds. `rate_limit`, `overloaded`, `server`, `invalid_key`, `no_model`, and `invalid_request` (`S796`) are what the provider says the failure is ([provider APIs](provider-apis.md#errors)); `http_status` is a status error with no stated kind. A `context_length` failure sets `ContextInfo.rejected_for_length`, cleared by the next reply, so `context usage` and the context meter can say the limit was the cause ([ADR-0019](../adr/0019-model-managed-context-by-edits-and-priority-selection.md)).
| `model.error` | yes | `req_id`, `error_kind`, `status?`, `message` |
| `model.side_request` | yes | `req_id` (`side_<ulid>`), `purpose` (an open string: `compaction`, `review` for the [reviewer](auto-permissions.md#cost), or `title`, `btw`, `handoff`, and `ask` for [a title, a side question, a handoff, and a question to another session](usage-records.md#side-questions-and-titles); the last five count no request), `provider`, `model`, `finish_reason`, `usage`, `latency_ms`, `cache_ttl?`. A request apart from the conversation got a reply ([ADR-0066](../adr/0066-compaction-keeps-the-conversation.md)). `servo usage` and budgets count its tokens and cost, and never a turn. Neither its input nor its text is recorded here: they are [beside the log](usage-records.md#what-they-said). |
| `model.unfinished` | yes | `req_id`, `purpose?`, `provider`, `model`, `usage`, `cache_ttl?`. A try that ended without the provider's count, with an estimate of it ([usage records](usage-records.md#requests-that-were-cut-off)). |
| `tool.started` | yes | `call_id`, `description`, `command`, `timeout_s`, `shell?`, `allowed?` (what let the line run: `{by, mode?, entry?, source?}`) |
| `tool.output` | no | `call_id`, `data` (text chunk) |
| `tool.vetoed` | yes | `call_id`, `plugin`, `reason`, `content?` (what the model reads; absent in a log written before it existed) |
| `tool.finished` | yes | `call_id`, `exit_code?`, `signal?`, `timed_out`, `interrupted`, `shell_reset`, `cwd?`, `duration_ms`, `output_inline`, `output_path?`, `output_bytes`, `output_lines`, `binary`, `parts?` (the [pictures](browser.md#pictures-for-the-model) that its commands handed over, each a `ContentPart`), `job?` (the background job that the command [goes on as](long-commands.md); there is no exit code or signal then), `annotations?`, `shell?`, `shell_cwd?`, `shell_unsaved?`, `shell_replaced?`. The last four are about a [named shell](named-shells.md#records), and `shell_reset` is true when it was new. |
| `pictures.shown` | yes | `call_id`, `pictures` [{`media_type`, `blob`, `name`, `caption?`, `width`, `height`}], `compare?`. What a command of the call [showed the person](pictures.md#showing-the-owner-a-picture), right after its `tool.finished`. The model does not read it. `name` and `caption` are redacted, and `compare` is true for two that lie over each other. |
| `shell.started` | yes | `shell_id`, `command`, `timeout_s`. A command a person asked the session to run, outside any turn ([ADR-0030](../adr/0030-person-run-shell-commands.md)). `shell_id` is minted as `shell_<n>` from the counter messages and turns share. `command` is the redacted copy. |
| `shell.output` | no | `shell_id`, `data` (text chunk, redacted) |
| `queue.changed` | no | `queue` [{`id`, `turn_id`, `steering`, `text`, `attachments?`, `files?`, `expand?`}], `unsent?` [{`id`, `text`, `attachments?`, `files?`, `expand?`}]. The messages a person sent that the model has not read, whole, each time the list changes: input steered into the running turn first, then the turns queued behind it. `text` is redacted, and begins with `from NAME: ` for one that came from somewhere else, `attachments` are file names, `files` [{`name`, `kind`, `bytes`, `sha256`}] says more of the same ones in the same order, and `expand` is as in `message.queued`. A wake and an `ask` are not messages a person sent and are not listed, nor is one whose turn starts at once. A message leaves the list when its turn comes up, when the running turn reads or refuses it, or when it is taken back, so one that is listed can be taken back. Between a turn coming up and its `user.message` its hooks run, and the message is in neither. One the running turn ended without reading stays under the same `id`, with a turn of its own. `unsent` is what still waited when the session was last open, in the order it had ([sessions](sessions.md#messages-that-wait)). |
| `shell.finished` | yes | `shell_id`, `msg_id`, `command`, `exit_code?`, `signal?`, `timed_out`, `interrupted`, `duration_ms`, `output_inline`, `output_path?`, `output_bytes`, `output_lines`, `binary`. The `tool.finished` fields less `cwd` and those about a shell, plus the command and the id of the message it folds to. |
| `command.reaped` | yes | `pid`, `outcome` (`stopped`\|`unverified`), `reason?` (present only when unverified), `session_id?` (present only when the group belonged to a descendant session that the resumed session settled, at any depth; the descendant's own log records its own groups without it, so absent means the command was the session's own, and a log written before the field reads the same). A command a killed Servo left running, recorded when a resume reconciles it ([ADR-0009](../adr/0009-record-a-reaped-command-in-the-log.md), [ADR-0027](../adr/0027-settle-descendants-on-resume.md)). |
| `command.invoked` | yes | `call_id?`, `invocation_id`, `name`, `argv` |
| `command.finished` | yes | `invocation_id`, `exit_code`, `duration_ms` |
| `turn.finished` | yes | `turn_id`, `reason` (`completed`\|`interrupted`\|`error`\|`stopped`), `stopped_by?` {`plugin`, `reason`, `kind?`, `hint?`}; `kind` is an open string, `limit` or `hook_fault` today |
| `child.spawned` | yes | `child_id`, `kind` (`child`\|`fork`), `spec` (including `model_role` when a role other than the default was asked), `agent_id?` (the id of the agent the session belongs to) |
| `agent.queued` | yes | `id`, `label`, `spec`. An agent was started, or one that had ended was continued ([subagents](subagents.md#records-and-recovery)). `spec` is the same type as `child.spawned`'s and holds the whole setup: `task` (what it was last told), `definition?` {`name`, `sha256`}, `instructions?`, `skills?` (names, read again each time the agent is opened), `model?`, `effort?`, `commands`, `limits?` {`requests?`, `tokens?`, `cost_micros?`}, `read_only?`, `unenforced?` (nothing held it to read-only, which the owner allowed), `fork?`, and `worktree?` {`source`, `branch`, `start`, `base?`}. The last one before an `agent.ended` is what the agent is held to. |
| `agent.ended` | yes | `id`, `state` (`finished`\|`failed`\|`limited`\|`stopped`\|`interrupted`), `child_id?`, `turn?`, `reported`. An agent stopped working. `reported` is true when nothing is owed to this session about it: this session stopped the agent itself. `child_id` is absent for one that never got a session and `turn` when no turn ran. An `agent.queued` with none after it was cut off by a crash. |
| `agent.directed` | yes | `id`, `label`, `started`, `text`. The owner started an agent or told it something with `/agents`, past this session's model. |
| `agent.directions` | yes | `msg_id`, `content` (text), `directed` [`seq`]. What the owner told agents, one part for each record in `directed`, read right after the `developer.message` that names the agents. It is not a message to this session: it runs no user hooks and names no session. |
| `context.edit` | yes | `op` (`drop`\|`summarize`\|`pin`\|`unpin`), `msg_ids` [msg_id], `text?` (the summary, for `summarize` only). A change to the model's view of the transcript, committed by the `context` command or any plugin holding the session's handle ([ADR-0019](../adr/0019-model-managed-context-by-edits-and-priority-selection.md)). Every id names a logged message; a tool result has none and is edited with the message that made its call. |
| `approval.requested` | yes | `approval_id`, `call_id`, `kind` (`sandbox.escalation`), `detail` {`exit_code?`, `denials` [{`operation`, `target`}], `grant?` {`write?`, `network?`}, `guarded?` (true when a file the owner's entries refuse is among the denials, so a run without the sandbox is not on offer)} |
| `approval.resolved` | yes | `approval_id`, `decision` (`allow_once`\|`allow_unsandboxed`\|`deny`), `by` (`user`\|`policy`\|`hook`) |
| `permission.reviewed` | yes | `call_id?`, `line`, `context` (`minimal`\|`commands`\|`scripts`), `answers?` [`{id, yes, probability?}`], `flag_above?`, `result` (`allow`\|`flag`\|`failed`), `reason?`, `wording`, `latency_ms`, `req_ids?`, `error?`. `wording` is 0 and `answers` absent for a line flagged because it could not be read ([auto permissions](auto-permissions.md#records)) |
| `permission.requested` | yes | `permission_id`, `call_id?`, `line`, `items?` [`PermissionItem`], `unreadable?`, `rerun?` (true when the line already ran once), `agent?` `{id, label, dir?}` (the agent that asks, by its number under the top session, such as `2.1`, with its label cut to a name and the links in `dir` resolved), `shell?` `{name, dir, changed?}` (the [named shell](named-shells.md) the line runs in, with the links in `dir` resolved and the names of the variables its earlier commands changed). `call_id` is absent for a Servo command invoked outside a running call, such as from a background job, and for an agent's question. |
| `permission.resolved` | yes | `permission_id`, `answer` (`deny`\|`once`\|`session`\|`always`), `by` (`user`\|`policy`\|`hook`), `reason?`, `keyed?` (of `reason`, as in `user.message`) |
| `permission.remembered` | yes | `kind` (`command`\|`file`), `pattern`, `access?` (`read`\|`write`, for a file) |
| `permission.forgotten` | yes | `kind?`, `pattern?`, `access?`; all absent when everything was forgotten |
| `permission.mode_changed` | yes | `mode` (`all`\|`auto`\|`manual`) |
| `budget.changed` | yes | `cost_micros?`. What the owner lets the session and its agents cost in all, set with [`budget.set`](rpc.md#what-the-session-connection-gains). Absent for no limit. The last one holds after a resume. |
| `grant.requested` | yes | `grant_id`, `call_id?`, `request` (`{type: "listen", ports, command}`, `{type: "site", site, address}`, `{type: "script", site, script}`, or `{type: "upload", site, files}`), `agent?` `{id, label, dir?}` |
| `grant.resolved` | yes | `grant_id`, `decision` (`deny`\|`once`\|`session`\|`project`), `by` (`user`\|`policy`\|`hook`) |
| `grant.forgotten` | yes | `port?` or `site?`; both absent when every session grant was taken back |
| `question.requested` | yes | `question_id`, `call_id`, `question` (redacted before commit), `title?`, `choices?` [`choice`], `multiple` (`false` absent; always written), `allow_blank?` (written only when `true`: a free-form answer may be blank), `warning?` (one line on what is not as usual), `only_choices?` (no answer but a choice), `own_words?` (written only when `true`: a choice question takes an answer without a choice). `refused?` (the warning says what was wrong with the answer before), `secret?` (a masked field), `one_line?`, `submit?` and `decline?` (words for the keys that answer and refuse), and `agent?` `{id, label}` (the agent that asks, in the log of its top session; `call_id` is then its number and its call, such as `2/call_7`). `recommended?` (a choice by its number), `previews?` [text], `steps?` [{`title`, `question`, and the fields about its choices}] for several asked together, and `later?` for one that [waits while the model works](questions.md). A model command, or a plugin outside a turn with a `call_id` of its own, asked the owner one question, free-form or single-select/multi-select when `choices` is non-empty. |
| `question.resolved` | yes | `question_id`, `outcome` (`answered`\|`declined`\|`cancelled`\|`withdrawn`), `said?` (only for a `later` question: what the model is still to be told, as in `question.answered`) |
| `question.answered` | yes | `msg_id`, `question_id`, `content` (what the model reads), `asked`, `title?`, `answer?` (redacted), `unattended?` (nobody was there to answer). What came of a `later` question, never a message that the owner typed. |
| `hook.completed` | yes | `event` (`HookPoint`), `handler` (`command#<index>`\|`http#<index>`), `outcome` (`continued`\|`stopped`\|`denied`\|`allowed`\|`asked`\|`error`\|`timeout`), `duration_ms`, `reason?` (redacted). One configured handler invocation finished, including no-ops, errors, and timeouts, recorded before its verdict is acted on |
| `hook.context` | yes | `msg_id`, `event` (`HookPoint`), `handler`, `name`, `content` (text), `quiet?` (only the model needs it, so a surface shows no line). What a [configured handler](plugin-system.md#configured-user-handlers-f51-adr-0040) gave the model at `session_start`, `user_message`, or `tool_after`, or why it kept the turn going at `pre_turn_end`. `content` is what the model reads: a sentence that names the hook and the event and says that it is not from the owner, then the redacted text between two lines with a random token. It runs no user hooks, is not read for mentions or skills, and does not name the session |
| `mcp.elicitation.requested` | yes | `server`, `request_id`, `mode` (`form`\|`url`), `message` (redacted). An MCP server asked the session to elicit input |
| `mcp.elicitation.resolved` | yes | `server`, `request_id`, `mode`, `action` (`accept`\|`decline`\|`cancel`), `source` (`user`\|`hook`\|`policy`\|`cancel`), `reason?` (for example `no_owner`, `unsupported_mode`, `missing_url`, `invalid_schema`, `unsupported_schema`, `invalid_answer`, `cancelled`) |
| `plugin.error` | yes | `plugin`, `point`, `message`. Emitted once per plugin per session for the first fault, naming the hook point where it happened and the error, panic, timeout, or invalid answer. |
| `run.result` | yes | `valid`, then `value` when it is true, or `errors` [{`path`, `message`}] and `answer` when it is false. How the answer of a `servo run --output-schema` that finished fits its schema ([visibility](visibility.md#structured-answers)). The last event before the session closes. `path` is a JSON pointer into the answer, empty for the whole of it. |
| `run.started` | yes | `limits?` {`requests?`, `tokens?`, `cost_micros?`}, `max_time_ms?`, `output_schema?`, `on_ask?` (`wait`\|`refuse`\|`fail`), `approve?` (`never`\|`always`), `from?`. A run began that goes on whether or not anybody watches it, and the session is held to these terms until its `run.ended`, in another process too ([detached sessions](detached-sessions.md#servo-run---detach)). Absent terms were not given, and without `on_ask` questions follow `session.on_ask_detached`. A later one takes the place of one that never ended. A fork does not take over the run it copied. |
| `run.ended` | yes | `turn_id?` (its last turn; absent when it had none), `reason` (as in `turn.finished`), `stopped_by?` (as in `turn.finished`; `plugin` is `core.run` when the time was up), `result?` {`valid`, `value?`, `errors?`, `answer?`} (as in `run.result`, for a run with a schema whose last turn completed) |
| `plugin.event` | yes | `plugin`, `kind`, `data` (opaque; namespaced by plugin) |
| `session.notice` | yes | `kind`, `message`, `models?`. `models` has the ids of the models that `message` names, of the provider that is asked, so that a surface can show their [names](config.md#display-names); a provider sends such a notice as `ModelDelta::Notice`, and its kind is `feedback`. A neutral outcome that needs no action, emitted for example by compaction as `kind: "compaction"`; not a warning, carries no hint, and is not part of the transcript the model sees. `kind` is an open string: a surface renders the kinds it knows (today `compaction`, and `feedback`, a short status for the person) and ignores any other while preserving the value in the log. |
| `session.progress` | no | `kind`, `message`. Something of a notice kind is running, `compaction` today, until a `session.notice` of the kind or a warning follows. Broadcast only, so a log never says something is still running after a crash. |
| `session.attention` | no | `kind` (`needs_you`\|`error`\|`finished`), `line`, `work_ms?`, `agents?`. The [events](visibility.md#notifications) that the owner is notified of, decided in one place in core. `line` is one of the fixed lines there. `work_ms` and `agents`, how many agents ended during the work, come with `finished`, which is sent however short the work was: a surface applies `min_work_s`. Sent on the session the owner has open, never on those of the agents below it, and never by a headless run. |
| `session.warning` | yes | `code`, `message`, `hint?`. Every current producer writes a non-empty `hint` saying how to resolve the warning; the field is omitted only on records written before hints existed, which replay as a plain remark rather than as a warning missing its hint. A plugin's `SessionCtx::warn(message, hint)` commits one with the plugin's id as `code`. A blocked prompt commits one with code `user_message_blocked` and the refusing plugin and reason in `message`. [Names in a message](sessions.md#names-in-a-message) have two: `mention_unread`, right after the `user.message`, says which files of it could not be read and why, and `skill_not_loaded` says which skill kept a message from being sent. `config_not_applied` says that a config changed during a turn [could not be applied](plugin-system.md#session-api) after it. A child session records its startup warnings in its own log rather than printing them: plugin configuration warnings with code `plugin`, the local log's missing-home warning with code `logging.file`, and a telemetry configuration warning with code `telemetry.export`, each with its message redacted. A resume commits one with code `prompt_cache` when the provider's prompt cache starts cold: the prompt is not the one the last request sent, or the encoder version moved (never when `caching.mode` is `none`, and never when the log holds no `model.request`). The loop commits `reasoning_effort` when a level is sent that no source lists, and when the endpoint rejects one. It commits `truncated` when a reply reaches the output token limit and `finish_reason` when a reply ends with an unenumerated finish reason, naming the value. |

Two of its kinds say what a slash command began, for a surface that shows the command as a message, and the model reads neither: `command.ran` with the `line` as it was typed and the `facts`, for one that sends the model nothing, and `command.stands` with the `facts` of a goal, each time that they change. They count only from the plugin that has the command. The types are `CommandNews` and `CommandFacts`.

`plugin.event` is the session-visible notification a plugin emits about its own domain. The `sandbox` plugin's `macos` executor emits `{ plugin: "sandbox", kind: "network.denied", data: { ts_ms, session_id?, command_id?, host, port, reason } }` when the egress broker refuses a destination; destination host, reason, and `command_id` are redacted before the session commits the event, and the same redacted metadata is appended as JSONL to host-wide `<servo_home>/logs/network-denials.jsonl` (a `0600` file in a real `0700` directory opened without following symlinks, `event: "sandbox.network.denied"`). If that append fails, the broker emits a `session.warning` event with code `sandbox.audit` carrying a redacted message and its hint instead of discarding the failure. No request or response content is recorded. The event is metadata only and grants nothing. The same `session.warning` code reports that the executor cannot read kernel refusals. Code `sandbox.listen` reports a listener still open to others after a job was ended, or that the local ports could not be checked.

`approval.requested` and `approval.resolved` record a request to rerun a `bash` call the sandbox refused ([executors](executors.md#escalation-on-denial)), or a command a person ran, whose `call_id` is its `shell_id` ([executors](executors.md#person-run-commands)). Empty `denials` with no `exit_code` is a person's command asked about before it has run, because it reads a secret the sandbox blocks: the answers are `allow_unsandboxed` and `deny`. `detail.grant` is the narrow grant on offer, absent when only an unsandboxed run would get past the denials; `network` is `"open"` or `{"hosts": ["host:port"]}`. A `permission_request` hook may answer `allow` (granting only the offered capabilities once), `deny`, or `ask`; `by: "hook"` records a hook-made decision and skips the owner question. Both are persisted and neither adds a message.

The `permission.*` events are about whether a line may run at all ([permissions](permissions.md#records)). They are apart from `approval.*`, which is typed for a sandbox rerun. A `PermissionItem` is `{kind, words?, path?, access?, start?, end?, verdict, cause, suggested?}`: a command by its `words` with quotes removed, where `null` is a word known only when the line runs, or a file by its absolute `path`. `start` and `end` are byte offsets into the redacted `line`, absent when the part is not in it as written. `cause` is `{type: "entry", entry, source?}`, `{type: "mode", mode, source?}`, `{type: "reviewer", reason, flagged, failed}`, or `{type: "guard", reason}`. `allowed.by` is `read_only`, `entry`, `session`, `mode`, `project_edit`, `reviewer`, or `owner`. Where the parts of a line had different reasons it is the last of these that applies, so a line someone answered for says so. It is absent in older logs and when a plugin answered. A refused line has no `tool.started`: the model reads a `tool.vetoed` whose `plugin` is `permissions`.

`question.requested` and `question.resolved` are a separate plane from approvals ([ADR-0035](../adr/0035-owner-questions.md)): `QuestionId` carries the `q_` prefix, and question events, outcomes, and records cannot deserialize as approvals or `ApprovalDecision`. `question` keeps its exact whitespace for display; `title` and each choice are trimmed, non-blank, single-line, and choices are distinct, while `multiple` requires choices. `details` (said of a choice while the owner is on it), `groups` (the heading it stands under), and `picked` (the choices that start picked, which needs `multiple`) are optional, and `ask-user` sets the first and the last with `--detail` and `--selected`. A model's question, title, or choice that holds an invisible or control character, other than a line break or tab, is refused. The title, question, choices, and what is said about them are redacted before the event is committed and validated again after redaction; `title` and `choices` are omitted on the wire when absent and `multiple` is always written, so older events decode as free-form, untitled, single-choice requests. `Cancelled` stops the command that asks and decides nothing, which a surface offers for an agent's question. `QuestionReply` is typed: a free-form question accepts only `Answered(String)`, with a non-blank answer unless the request set `allow_blank`, while a choice question accepts only `AnsweredChoices { choices, context }` — exactly one offered choice for single-select or one or more distinct offered choices for multi-select, plus optional non-blank additional context. A question that takes `own_words`, as each choice question of `ask-user` does, also accepts `context` with no choice. A question that Servo or an MCP server asks does not, because its asker reads nothing but the choices. A question with `secret` accepts only `Secret`, which no other question takes and whose value no event holds. A surface that cannot mask the field answers `Unavailable`. The TUI submits a multi-select answer's choices in offered order. `ask-user` prints the chosen choices joined with `\n` and, when context is present, appends a blank line, `Additional context:`, and the raw context. For an answer with no choice it prints `None of the choices was picked. In the owner's own words:` and the words. Except for a [`later` question](questions.md#contracts), the owner's answer and context are never stored in a question event, snapshot, or log field, and travel only as the command's stdout through the ordinary bash tool-output path. Both records are persisted and neither adds a transcript message; `question.answered` does. An unanswered question, unless it is a `later` one, is closed `cancelled` by session teardown, turn cancellation, recovery, or fork of a source that left it pending; no answer is synthesized.

`grant.requested`, `grant.resolved`, and `grant.forgotten` record the owner's answer to a grant, such as a local port that a job may listen on or a site that the browser may open. `grant.requested` carries `grant_id`, optional `call_id`, a typed request (its command, address, script, or files redacted before commit), and optional `agent`. `grant.resolved` carries `grant_id`, the decision (`deny`, `once`, `session`, `project`), and `by` (`user` or `policy`). A session answer is folded from its requested/resolved pair and excluded from copied fork records; `grant.forgotten` with `port` or `site` drops that session grant, and without it drops all of them. An unanswered request is closed as `deny` by `policy` on recovery or fork.

`shell.started`, `shell.output`, and `shell.finished` are one command a person ran, which has no `call_id` because the model did not call it. The start and the end are committed and the output is broadcast only; a command that ended has exactly one `shell.finished`, and a resume writes the one a dead process owed it. A `command.invoked` from inside the command carries its `shell_id` as `call_id`. The three types are additive within a schema version: a build that shares the schema but does not model a type preserves the record as an unknown payload rather than rejecting the log as corrupt.

`ContentPart` is `{"type":"text","text":…}`, or an attachment that names a blob in
the session's store instead of carrying bytes: `{"type":"image","media_type":…,"blob":…,"name"?:…}`
for an image, `{"type":"document","media_type":…,"blob":…,"name":…}` for a PDF, and
`{"type":"audio","media_type":…,"blob":…,"name":…}` for a WAV or MP3 recording.
`blob` is a `sha256:` reference and `name` is the file name the person gave; an image
logged before attachments shipped has no `name` and reads and writes as it did. The enum
is non-exhaustive in the SDK, so a provider plugin's wildcard arm is where it reports a
part its dialect cannot send. A developer message carries text parts. It is encoded with
the `developer` wire role on `chat_completions` and `responses` and as marked user text on the
other built-in APIs, and never folded into the system prompt. The bytes behind a reference ride beside the messages in
`ModelRequest.media`, which is never serialized: a hook, the log, and a stored
`messages_blob` see references only ([providers](providers.md)).

A provider that numbers its blocks sends the number with each fragment, and pieces of one kind
with the same number join into one block even when they are not adjacent. An unnumbered fragment
joins the newest block when it is of the same kind.

Host redaction treats all of one kind's blocks as one string as well as block by block, since
that is how they are read back.

- **Live.** The blocks of a kind share one redaction buffer, so words held at the end of a block
  are shown under the next one's number. A fragment for an earlier block is not streamed: a
  reader joins live pieces by number, and would put together words the redactor never saw side
  by side.
- **Recorded.** Each block keeps its own redacted words when they agree with the redacted run. A
  secret found only in the run leaves it, redacted, in the first block of that kind with the
  others empty. When the two passes find different secrets, the run is replaced by the marker.

A `model.delta` carries exactly one kind — `text`, `reasoning`, or
`tool_call_delta` — so a reader never guesses whether a fragment is a thought or
an answer. `thought_ms` is the measured wait from the request to the first
`reasoning` delta, and both it and `reasoning` are absent when the reply carried
none rather than present and empty, so a provider that never reasons encodes and
logs exactly as it did before. While host redaction is active, reply text and
reasoning deltas are emitted incrementally as the redactor releases each safe
prefix, holding back only a tail that may still complete a secret, so a secret
split across chunks cannot leak; tool-call id and name metadata is streamed as
it arrives so the live row opens. A `description` that comes first in the
arguments follows as soon as it is whole, redacted, so the row says what the call
does while its command is still being written. The rest of the arguments is
buffered until the attempt ends and emitted redacted. A tool call also releases
the tail held before it: words that come after one are then shown when the
attempt ends, or not at all when they complete a secret with that tail. The
redacted `model.response` remains the committed record.

`reasoning_effort` is a free-form single-token level, absent when none is in force
([configuration](config.md) says which levels a model takes). The fold's stored
override starts from `session.created`'s level, if any; a `reasoning.changed`
sets it to its level and an absent field clears it; a `session.resumed` that
names a level replaces it and one without leaves it alone. Replaying the log's
model changes and reasoning changes also reconstructs the remembered level per
provider/model. `model.request` records the effort the round actually asked for,
which may come from the configured default when no override is stored. Selecting a level never changes
the conversation or adds a message.

### Fold to messages

The default view (`identity` policy) builds the request messages in log order:

| Event | Message |
|---|---|
| `user.message` | `{role:"user", content, name?}`. The transcript message's optional `name` is the participant name, absent when blank, and an assistant message carries one the same way; a tool message never does. The `user.message` event carries no name field and no surface sets one yet, so a message rebuilt from the log has none (`S425`). A steered message folds exactly like the one that opened its turn: where it sits in the log is where the model reads it, so a resume rebuilds the conversation the live turn saw. |
| `outside.message` | `{role:"outside", content}`, a role of the canonical transcript only: `chat_completions` sends it with the `user` wire role, and joins the texts that follow each other. Its delimiters are in the content, so every replay sends the same bytes. |
| `developer.message` | `{role:"developer", content}`. A wake's message is encoded by `chat_completions` with the literal `developer` role, and the fold keeps it at its log position. |
| `agent.report` | `{role:"report", content}`, a role of the canonical transcript only: every built-in API sends it with the `user` wire role, because an agent may have read hostile text and must not speak with the harness's authority. It is a role of its own here so that nothing that looks for the owner's words finds it. |
| `hook.context`, `question.answered` | `{role:"report", content}`, as for `agent.report`. |
| `agent.directions` | `{role:"user", content}`. |
| `agent.queued`, `agent.ended`, `agent.directed` | Nothing. |
| `message.queued`, `message.withdrawn` | Nothing: the `user.message` or `outside.message` of the turn that reads a message is the message. |
| `model.response` | `{role:"assistant", blocks, reasoning_details?, reasoning_field?}` with the reply's ordered text, reasoning (with any provider `opaque` metadata), and tool calls. Reasoning (and `reasoning_details`, and the `reasoning_field` it arrived in) is carried only when the reply had some, so a resume draws the thought the live turn drew and the next request can echo it back. Tool calls are dropped when `interrupted` and the call never got a `tool.started`, in which case the synthesized result covers it. |
| `tool.finished` / `tool.vetoed` | `{role:"tool", tool_call_id, content: [{type:"text", text: <result header + output_inline>}, …parts], is_error, annotations?}`. A vetoed call's text is its `content`, which starts with `Not run:`, or `denied by <plugin>: <reason>` for an event without one, and its result is an error. `annotations` is what `tool_after` hooks recorded about a `tool.finished`, a list of `{plugin, kind, data}` copied from the event and omitted when empty. The host sets `plugin`, redacts the strings in `data`, and records no more than 16 KiB of them as JSON for one call, warning under the plugin's id about one it drops. No provider encodes them, and a log written before they existed folds with none. |
| `tool.finished` (interrupted, synthesized by a resume) | The same, with `output_inline` saying what became of the command the dead process was running when a `command.reaped` record says it was still there. When that call was hosting a command and a session below it left something behind (a running group, an open turn, or a session the resume could not settle), it names the sessions it was waiting on and says what became of their work instead. |
| `shell.finished` | One `{role:"user"}` message at the log position of the event, with the event's `msg_id`: `<shell command="…">`, a newline, what a `tool.finished` of the same outcome folds to (the result header and `output_inline`), a newline, `</shell>`. The command is an attribute with `&`, `"`, `<`, `>`, and line breaks escaped (`&amp;`, `&quot;`, `&lt;`, `&gt;`, `&#10;`, `&#13;`); the result has `</shell` and `<shell`, in any letter case, turned into `<\/shell` and `<\shell` (`</SHELL` becomes `<\/SHELL`), and its trailing newlines dropped, so neither can close or reopen the block; every other reserved block tag in the result (`<file`, `<skill`, `<github-reference`, and their closers) is written the same way ([sessions](sessions.md#names-in-a-message)). It is a user message because a tool message is paired with the call in an assistant message that made it, and a person's command has no call ([ADR-0030](../adr/0030-person-run-shell-commands.md)). It has an id, so `context.edit` can drop or summarize it. |
| `shell.started` | Nothing: only the end of a command is a message. |
| `shell.finished` (interrupted, synthesized by a resume) | The same, with `output_inline` saying what became of the command the dead process was running, as for a `bash` call. |
| `context.edit` | Nothing in the fold itself: the transcript stays whole and the edit is carried on `SessionSnapshot.edits`, in log order, for the context policy to apply. Live and after a resume the same log gives the same edits. |
| `approval.requested` / `approval.resolved` | Nothing: the call's result carries what the model is told. The snapshot lists each request with its resolution. |
| `hook.completed` / `steer.refused` / `mcp.elicitation.requested` / `mcp.elicitation.resolved` | Nothing: hook outcomes, refused steers, and MCP elicitation records are bookkeeping, not transcript messages. |
| `permission.*` | Nothing: a refused call's `tool.vetoed` carries what the model is told. A resume reads the answers and the mode back from them. |
| `question.requested` / `question.resolved` | Nothing: the answer, when there is one, reaches the model only as the command's stdout in the call's tool result. `SessionSnapshot.questions` lists each request with its redacted question, title, choices, `multiple` flag, and outcome, never its answer. The question, title, and choices are display-safe like other folded text (an MCP elicitation reaches the owner as one of these records), and a choice answer may name a choice as recorded or as shown; the command receives the recorded one. |
| `command.invoked` / `command.finished` | Nothing: an invocation is a record of a plugin command, not a message. A resume writes the missing `command.finished` (exit code 1) before the synthesized `tool.finished` of the call that hosted it. |
| `reasoning.changed` | Nothing: reasoning effort is request metadata, not a message. The next request carries it as `model.request.reasoning_effort` when one is in force. |
| `session.notice` | Nothing: a notice is a surface outcome (a compaction report), not a transcript message and never sent to the model. |
| `model.unfinished` | Nothing: it is what a try that was cut off is estimated to have used. |
| `model.side_request` | Nothing: it is what a request apart from the conversation used. What the plugin did with the answer, such as a `context.edit`, is its own event. |
| `run.result` | Nothing: it judges the last answer, which is already in the transcript. |
| `session.read_only` | Nothing: the system prompt says that the session may not write. |
| `project.held`, `project.released` | Nothing: the plugin that holds the project tells the model. |
| `session.only_command` | Nothing: the system prompt says which command it is. |
| `run.started`, `run.ended` | Nothing: they are what the harness holds the session to, not a message. |
| `session.renamed` | Nothing: a name is the session's label, not a message. |
| `fork.taken`, `fork.untaken` | Nothing: they are what the owner did with the files of the fork. The source's model is told in its own session |
| `session.moved` | One developer message saying which folder the session left and which it has, ahead of the next `user.message` or `developer.message`. With `fork`, it goes on with [what a fork is told](fork-worktrees.md#what-the-fork-is-told) |

Text the fold puts in a message, snapshot, warning, or error, and a session's
title in the index, is passed through `servo_agent_plugin_sdk::display_safe`:
terminal escape sequences, control characters other than
newline and tab, and the bidirectional formatting characters
U+202A–U+202E and U+2066–U+2069 are left out. The log keeps the recorded values;
only the folded view a model or surface reads is cleaned. A surface that adds
its own styling applies it after cleaning so its sequences are not removed.

The `core.edits` policy (`EditContextPolicy`, in the SDK, registered by the `context` plugin) applies the edits to this view in log order. `drop` leaves a message out; `summarize` leaves its messages out and puts one user message `[summary of earlier context]` plus the text where the first stood; a pinned message ignores a later `drop` or `summarize`, and a pin never restores a message an earlier edit removed; `unpin` withdraws a pin. A tool result follows the assistant message that made its call, so a call and its result are kept or removed together. An id the snapshot does not hold is ignored, which is why an edit is checked when it is made (it must name at least one held message, and a summary needs text) rather than when the view is built. A request built through an editing policy differs from the transcript `message_ids` cites, so `model.request` records `messages_blob` and a replay reproduces the bytes that were sent.

The system message is the session's current system prompt: from the latest of `session.created`, `session.resumed`, `session.reloaded`, and `prompt.renewed`. A `session.reloaded` is committed only after the refreshed prompt, plugins, hooks, commands, provider, executor, and context policy are all ready, so a failed reload leaves the previous record in force. It is never part of `message_ids`. A `model.request` hook that replaced the prompt changes what was sent without changing this message, so `model.request.system_prompt_sha256` is the hash of the prompt that went out and may differ from the one the session recorded. The same holds for the other two inputs a hook may rewrite: `message_ids` names the transcript the round was built from, and `messages_blob` is present only when what was sent differs from what the log and `context_policy` give, holding `{"changes":[{"at","removed","messages"}]}`: each change puts its `Message` values where that list has `removed` messages from index `at` on (older logs hold the JSON array of every message sent); `tools_blob` is present only when the tool list is not the built-in `bash` schema (a hook changed it, or the session was started without tools, which records the empty list), holding the JSON array of the `ToolDefinition` values. Absent means the cited transcript and the built-in `bash` schema are what went out, so a log written before either field existed reads as one.

<a id="serve-protocol"></a>

## Session connection

A surface in another process drives a session over a Unix socket. `servo_agent_core::connection` holds
both ends (`Server`, `Client`), and `servo_agent_protocol::connection` the types, each of which names
its method and its answer. The host of each interactive session opens such a socket.
Why it works this way is in [detached sessions](detached-sessions.md#the-connection).

- **Transport:** a stream of JSON-RPC 2.0 messages, one per line, with calls in both directions. Each side
  numbers its own calls. A line is at most 1 MiB, and a longer one ends the connection.
- **Pieces:** a message over 256 KiB is sent as `piece` notifications `{id, data, last?}`. Joined in order,
  the `data` of one `id` is the message. Other messages may come between them.
- **Socket:** `run/servo-<uid>/<ulid>-<number>.sock` or the shorter folder, as for the dispatcher, with
  mode `0600` in a folder of mode `0700`. The ULID is one for all sockets of a process. The host also
  checks that the other side is the same user, and a client that it is the
  [process the host's file names](detached-sessions.md#security). It serves at most 64 clients at once. A
  client can have 256 calls waiting for their answers, and 8 more to `interrupt` and `stop` with. Another
  one is refused.
- **Greeting:** the first call is `hello`. Before it, and when the protocol number differs, the host answers
  only `stop` (and `leave`, once greeted) and refuses the rest with `-32010`. `hello` and `stop` never change.
  A client that has not said hello within 5 seconds is let go.

| Client to host | Params | Answer |
|---|---|---|
| `hello` | `protocol`, `version`, `client` (`surface`\|`preview`\|`script`), `env?` {`SSH_AUTH_SOCK?`, `SSH_CONNECTION?`, `DISPLAY?`, `WAYLAND_DISPLAY?`, `XAUTHORITY?`}: what a surface has of these, for the [commands of the session](detached-sessions.md#the-environment). The host reads no other name, and refuses a value over 4,096 bytes or with a NUL without repeating it | `protocol`, `version`, `session_id`, `running` {`turn`, `queued`, `jobs`, `agents`, `slash`}: the agents that work or wait for a slot, and the slash commands of any client |
| `open` | `limit?` (400, at most 4,000) or `after?` (a `seq`) | `page` {`events`, `more`}, `live` [event], `waiting` [event], `queue`, `unsent?`, `position`. Events follow from there. A `seq` past the log's end is refused |
| `history` | `before` (a `seq`), `limit?` | `events`, `more` |
| `view.open` | `limit?` (200, at most 1,000) | `blocks`, `older`, `newer`, `queue`, `unsent?`, `position`. [The conversation as blocks](rpc.md#the-conversation-as-blocks), for a client that does not `open` the events. Its changes follow from there |
| `view.history` | one of `before`, `after`, or `around` (a block's `id`), `limit?` | `blocks`, `older`, `newer`, as of the last change that was told. Refused before `view.open` |
| `view.close` | none | `{}`. No more changes, and `view.history` is refused again |
| `place` | `from?`: the ID of the session that what follows was typed in, when that is another one | `note?`, `moved?` {`session_id`, `cwd?`, `warnings?`}. [Where the session goes on](#where-a-session-goes-on), which a client asks right before the first message |
| `send` | `text`, `attachments?` [id], `expand?` [{`start`, `end`}], `front?`, `typed?`, `keyed?`, `from?` | `turn_id`. The message is in the log before the answer, which can [wait for the provider's key](sessions.md#messages-that-wait); an `interrupt` then refuses it. Refused, also when it would queue, if the model does not take a file, the session cannot keep it, or an `id` is there twice. Its files are gone all the same, so a client that sends it again uploads them again. `expand` says where in `text` the person typed a name, in bytes. A range that holds none, overlaps another, or names a skill the session does not have is refused as well. `front: true` puts the message ahead of the ones that wait, which is how one that was next goes back after an edit. `typed` is the line the person typed, when a command such as a skill's made `text` differ from it: only that [counts as the owner's](auto-permissions.md#what-the-reviewer-sees). `from` names [where the text came from](detached-sessions.md#sending-from-a-script) when it is not the sender's own. A name that is none, one with an `expand`, and one to an agent are refused |
| `steer` | as `send` | `delivery` (`steered`\|`queued`), `turn_id` |
| `queue.take` | `queue_id` | The message as `send` takes one, with its `from?` and `typed?`, and `attachments?` [as `attachment` answers]. Takes one that was not sent as well. Refused once the message has left both lists. The message is then the client's: one that is lost before it reads the answer takes it along |
| `queue.drop` | `queue_id` | `{}`. Refused as `queue.take` is |
| `queue.send` | `queue_id` | `turn_id`, as for `send`. For one that was not sent only |
| `turn.retry` | none | `turn_id` of the turn that goes on with the newest one, which failed. See "Trying a turn again" below |
| `complete` | `kind: "file"`, `typed`: what follows the `@`, as far as it goes | `rows` [{`value`, `label?`, `detail?`}], `reading`. A folder ends in `/`. Best first, at most 100 rows and 64 KiB. `reading` says that the session still reads its folder and may have more to a later question, and the answer never waits for that. A file that the sandbox protects is not among them |
| `complete` | `kind: "reference"`, `typed`: the digits that follow the `#`, or nothing | The same, for the [issues and PRs](github.md#completion-list) of the project. `absent` is true when a `#` names nothing in this session, and no list opens. `problem` says why there are no rows, and a row's `state` [how it stands](github.md#how-it-stands) |
| `complete` | `kind: "session"`, `typed`: what follows the `&`, `all?` | The same, for the [other sessions](session-messages.md#naming-a-session) of the project, or of all projects with `all`. `absent` is true when there is none to name. A last row of the kind `elsewhere` is no name: its `detail` says how many of other projects match |
| `complete` | `kind: "arguments"`, `command`, `typed` | The same, from the command itself, with the same limits. Nothing the command would show or send comes of it, and one that fails has no rows. Refused for a command the session does not have |
| `attachment` | `name`, `data_b64` | `attachment_id`, `name`, `kind`, `bytes`, `sha256`. The file is checked here, and kept for this client until a message names it, 128 MiB in all |
| `attachment.release` | `attachment_id` | `{}`. Lets go of a file that no message will name. One that is gone already is no error |
| `interrupt` | `jobs?`, `run?` | `{}`. With `run`, the [run](agent-sdk.md#what-servo-rpc-gains) that a message with `terms` began ends too, with the agents and jobs it started |
| `shell` | `command` | `shell_id` |
| `set` | `{"model": …}`, `{"effort": …}` (null clears it), `{"name": …}`, or `{"mode": …}` (a [permission mode](permissions.md#modes)) | `{}` |
| `reload` | none | the `ReloadReport` |
| `apply` | none | `when`: `now` with the `ReloadReport`, or `after_turn`. What a change to config needs to [apply at once](plugin-system.md#session-api) |
| `permissions.check` | `line` | `verdict`, `reviewed?`, `unreadable?`, `parts?` [`{text, access?, verdict, cause?}`]. What would become of the line, [without running it](permissions.md#checking-a-command) |
| `permission.covers` | `permission_id`, `item` (which of its `items`, from 0), and `glob` | `covers`, whether that item would run once the glob is allowed, by the rules that decide a command, and `problem?`, why no answer takes the glob. Nothing is remembered |
| `answer` | `approval_id` and `decision`, `question_id` and `reply`, `permission_id` and `answer`, or `grant_id` and `decision` (`deny`\|`once`\|`session`\|`project`) | `{}`. Refused when that request is not pending |
| `answer` | `permission_id`, and `answer`: `"once"`, `{"session": [glob]}`, `{"always": [glob]}`, or `{"deny": {"reason"?}}`. A glob is `kind` (`command`\|`file`), `pattern`, and for a file its `access` | `{}`. The first answer counts: see "Permission answers" below |
| `slash.run` | `name`, `args` | `outcome` (`done`\|`cancelled`), when the command has ended, and `done?` when it said with `FrontendServices::done` that it did its work. One at a time for each client |
| `slash.cancel` | none | `{}`. Refused for a command that does not allow it |
| `page.detail` | `page_id`, `row`, `sheet?` (`details`\|`records`\|`request`\|`request_body`\|`whole`, for a page of type `browser`) | `text`, or for a `browser` page `parts` |
| `page.find` | `page_id`, `text`. Refused for a page that is not a `browser` | `rows`, ascending |
| `page.act` | `page_id`, `action`, `rows?`: the ids of the rows it is done to. Refused for a page that is not `open` | `{}`, once the command has done it. The page takes no other act until then |
| `page.preview` | `page_id`, `text`: what is being typed in answer to a `ui.page.ask` that `previews` | `parts`: what the text comes to |
| `aside.close` | `aside_id` | `{}` |
| `data` | `source: "prompt"` | `report`: the prompt, its parts, and the tool definitions |
| `data` | `source: "request"`, `seq` | `request`: `verified`, with `body`, or with `reason` and `hint` |
| `context.use` | none | `used?`, the last request's input tokens unless the context was edited since, and `window?`, and `parts?`, the name and the estimated `tokens` of each kind of thing it holds: the system prompt, the tools, the commands, the MCP servers with all that the `mcp-<server>` commands printed, what each plugin adds to the prompt, such as the skills, and, when `used` is known, what the other commands printed and the conversation, which is the rest. What else the context holds stays with the host, since that grows with the session. Answered while a turn runs |
| `present` | `as`, `in_view`, `on_lost?`, `reopens?`, `env?` | `{}`. How much the client counts [from here on](rpc.md#what-the-session-connection-gains) |
| `auto_merge.*` | | [Reading and steering auto-merge](auto-merge.md#for-an-app) for a client that is not a terminal. `auto_merge.changed` is told to one that has read it |
| `jobs.list` | none | `jobs`: the commands that run in the background, then those that have ended, each with its `state`. `jobs` in the session's state has the ids of those that run, so a client asks again when these change |
| `jobs.log` | `id`, `lines?`, 2,000 at most | `text`: the end of what the job printed, `more` when there is more before it, and `truncated` when its log is full |
| `jobs.stop` | `id` | `{}`, once the job has ended |
| `browser.offer`, `browser.ask` | | What an app [with a browser](browser.md#how-it-is-held-to-this) says |
| `commands.offer` | none | `{}`. This client runs the tools of an [agent in code](agent-sdk.md#what-servo-rpc-gains), for as long as it is connected |
| `leave` | `end?` | `goes_on`: whether the session goes on. With `end` the host ends it unless another surface has it, and then only the turn stops |
| `stop` | none | `{}` |

| Host to client | Kind | Holds |
|---|---|---|
| `event` | told | `{"type":"event","event",…}`, or `{"type":"lagged","dropped"}` |
| `event` with `agent` | told | The same, of an agent the client has open |
| `view.block`, `view.text`, `view.removed`, `view.queue`, `view.plan` | told | A block, more of the text of one, the `id` of one that is gone, what waits, or how the [plan](plans.md) stands, after `view.open` |
| `view.agent` | told | `agent` and `change`: a change to the blocks of an agent whose view the client has open. `change` holds one of `block`, `text`, `removed`, and `queue` |
| `agent.closed` | told | `agent`: its session closed, and none of its events or changes follow |
| `state` | told | The groups `session`, `model`, `activity`, `guard`, `permissions`, `jobs`, `agents`, `display`, `commands`, `prompt`, `surfaces`, and `ports`, where the jobs of the session may listen. All of them after the greeting, `agents` a moment later, then each one whole when anything in it changed. `model` has `main` while a backup answers in place of the model that the owner chose |
| `browser.run`, `browser.cancel` | asked, told | [A `browser` command](browser.md#how-it-is-held-to-this), for a client that offered one |
| `command.run`, `command.cancel` | asked, told | `call`, `command`, `subcommand?`, `arguments`: a [tool of the program](agent-sdk.md#what-servo-rpc-gains) that offered them. Answered with `text` and `is_error` |
| `ui.print` | told | `text`, `notice?` |
| `ui.progress` | told | `notice`, `text`: what the client's slash command is busy with. It stands until a `ui.print` with the same `notice` or a `ui.warn`, and at the latest until the answer to `slash.run` |
| `ui.warn`, `ui.submit` | told | `WarnParams` and `SubmitParams` in `protocol/src/plugin_host.rs`. A `ui.warn` right before the `state` that says `ended` is what was wrong with how the session ended |
| `ui.aside` | told | `aside_id`, `title`, and later the same with `text` or `error` |
| `ui.ask`, `ui.pick` | asked | `AskParams` and `PickParams` there |
| `ui.form` | asked | `form`: `kind`, `title`, and `inputs`, each with `name`, `about?`, what it `takes`, `optional?`, `default?`, `values?`, and `wrong?`. Answered with `sent` and the `values` by name |
| `ui.agent` | asked | `agent`: the one whose conversation the surface opens over the page that is up. Answered with nothing when the person goes back |
| `ui.model` | asked | `offers`, as `session.models` answers them, with `role` when the model is not for the conversation. Answered with `pick?` {`model`, `effort?`, `save_default?`}, and with nothing when the person backed out |
| `ui.page` | asked | `page_id`, `title`, `content`: text, text in `parts` (a `text` part with an optional `marker`, a `note`, a `rule`, or a `preview`), a `diagram`, or a table whose rows say with `has_detail` whether there is something behind them. With `open` the command goes on while the page is up, and takes `page.act`. Answered when it is closed |
| `ui.page.show` | told | `page_id`, `title`, `content`: another page in place of one that is `open`. Without `content` the command is done with the page, and it closes |
| `ui.page.say` | told | `page_id`, `text`: a line on a page that is `open` |
| `ui.page.ask` | asked | `page_id`, `previews?`, and `question`: `title?`, `text?` as parts, `field?` {`text?`, `hint?`, `secret?`}, `choices?` [{`label`, `note?`}], `start`, `path?`, `error?`, and `verb?`. Answered with `answer?`: `{"chosen": n}` or `{"typed": text}`, and with nothing when the person went back |
| `ui.provider` | asked | nothing: a slash command needs a provider that is not set up yet. Answered with `name?`, the one that is in the config now, and with nothing when the person went back |
| `ui.switch` | asked | a stored session's ID, or a new session's folder and worktree. Answered with the `id` and `cwd` it opened. A client that runs no slash command is asked once when the session [has moved](#where-a-session-goes-on) |

**Agents.** `open`, `history`, `view.open`, `view.history`, `view.close`, `send`, `steer`, `interrupt`, and `output.read` take an optional `agent`, the name the session has for it:
`3`, or `3.1` for one that agent 3 started. A client can have the session and any number of its agents open at once. Every
other method, `hello` and `stop` among them, is refused when it names an agent, rather than done to the session. So is an
agent the session does not have, and one spelled in another way than `state` spells it, such as `03`.

| With `agent` | Does | Answer |
|---|---|---|
| `open` | Follows the agent's session, with the same moment and order as the session's own, until `agent.closed`. Refused while the agent is not at work: it waits for a slot, is closing, or has ended. A `send` answered with `continued` can leave it waiting too. A client opens it once `state.agents` lists it as `running` | As for the session |
| `view.open`, `view.history`, `view.close` | The agent's conversation as blocks, also after it ended. Its changes come as `view.agent`, until `agent.closed`. What is open can be read until it is closed | As for the session |
| `output.read` | All that a command of the agent printed, also after it ended. `seq` is an event of its own log | As for the session |
| `history` | Reads it, also after it ended. `before` above every `seq` reads the newest page | As for the session |
| `send`, `steer` | Both do the same: a working agent reads the message before its next model request, and one that has ended goes on with it. One that is closing is waited for. They carry no files and name none, and `front` changes nothing | `delivery` (`queued`\|`delivered`\|`continued`) |
| `interrupt` | Ends the agent, with its jobs and everything it started. Refused for one that has ended | The agent as `state` lists it, once it has ended |

**Trying a turn again.** `turn.retry` starts a turn that asks the model with what the log has, so every message is in the log
once and nobody types anything. It takes the model and the settings chosen by then. It runs `turn_start` hooks, and no `user_message`
ones. When the failed reply broke off in the middle, the model is told so in a quiet `developer.message`, because some models refuse
a request that ends with their own words. It is refused with `busy` while a turn runs or waits, and with `not_available` when the
newest turn did not fail: one that was interrupted, or that a budget or another plugin stopped, is not tried again. This also works after a resume.

**Permission answers.** The first one to reach the session counts. A `permission_request` hook, an interrupt, another
client, and an answer to another question that covers this one close it too, and an answer that comes after is refused.
For `session` and `always` the globs are checked as the terminal's own are: each has to parse, be of a kind and a use
the question asks about, and hold no character that [cannot be seen](permissions.md#security). A glob is at most 4 KiB,
and so is a reason to refuse. There are no more of them than things the question asks about. None is taken for a line
that could not be read whole, and `always` is refused where [an `allow` entry would not settle
it](permissions.md#asking-the-owner). A refused answer leaves the question open and writes nothing. A glob that does not
cover the command is taken, as in the terminal, so the client has to show that it does not.

Only for an `always` that counts does the host write the entries to the owner's config. The client is answered, and the turn
goes on, once they are there. They are written also when the client has left in between. If a write fails, the answer holds
for the session only, and the client that gave it is told why with `ui.warn`, which can come after the answer. An interrupt that comes after the answer stops
the command but not the answer. The turn then waits for the entries for at most 500 ms, and records an answer for the
session if they are not there by then, though they are still written.

[An agent's question](permissions.md#questions-from-agents) is the session's. It comes with the session's own events and in
its `waiting`, with `agent` in it, and is answered without naming the agent. All of the above holds for it, with the agent's
end in place of the interrupt. A client that has only the agent open sees the command wait, and then what came of it, but not
the question. So one that is to answer opens the session as well.

**One moment.** `open` is answered from one hold of the lock every event is recorded under. `live` is the reply and
command output that no committed event holds yet, as `model.delta`, `tool.output`, and `shell.output` events with their
pieces joined; of a command's output it keeps the last 64 KiB. `waiting` is the `approval.requested`,
`permission.requested`, `grant.requested`, and `question.requested` events with no answer. All of it is events, so a client folds it as it folds the stream. A page
starts where no call is open: at a message that opens a turn, at `shell.started`, or in a very long turn at a
`model.request`.

**A page is one message**, so its events are at most 8 MiB as JSON, and more only where a single turn or round of one is
longer. That holds for `after` too: a client that missed more than a page is given the newest of it. It sees that by a
first event past `after` + 1, and asks `history` for those between.

### Where a session goes on

A new session can [get a worktree of its own](surfaces.md#cli-surface) with its first message. A client asks for that with `place`,
once it has a message and before it sends it. The answer says that the session stays, with a `note` when there is something
to say of that, or in `moved` which session took its place: its ID, its folder unless the path is not UTF-8, and what
there is to warn of. By then the new session has
[a socket and a host file of its own](detached-sessions.md#finding-and-starting-a-host), in the same process. The client
connects to it and sends the message there. When the question cannot be settled, the call fails, the session is as it was,
and the next `place` asks again. Once it is settled, everybody who asks is told the same. A session that has begun stays.

- **Settling begins once no slash command and no setting is at work in the session.** Only whoever asked waits for that, and a session with a turn stays at once.
- **While it is being settled**, every client's `send`, `steer`, `shell`, `slash.run`, `set`, `reload`, `apply`, `interrupt`, and
  `stop` wait, and so does every other call that gives the session something to do or changes it. Then they are done to the session that is left, in the order they came. What a client says to the first
  session afterwards is done to the new one too, so nobody has to say anything twice.
- **Every other client is asked to go there** with `ui.switch`, once, and after the slash command it runs. The first session
  ends when they have gone, at the latest after 5 seconds, but not while one of their commands runs.
- **What a message names was typed in the first session's folder.** A client that sends it over the new connection says so
  with `place` and `from` right before it. That counts for one message, and only from the session that was left.
- **When whoever asked is gone** before the worktree is there, it is taken away again and the session stays. So it does when
  the session is stopped meanwhile.

**Order.** Events, `state`, and the answers to calls that change them (`hello`, `open`, `place`, `send`, `steer`, `queue.take`,
`queue.drop`, `queue.send`, `turn.retry`, `shell`, `set`, `budget.set`, `reload`, `apply`, `servers.give`, `slash.run`, `view.open`,
`view.close`, `auto_merge.status`, `leave`) arrive in the order they were made. The
host gives such an answer only after every event the session had made when it was ready, and after what had changed in
`state` by then. After the answer to `open` come the events since its moment, and only then what changed in `state`. A
`state` is never ahead of the events before it, and can be a moment behind them. A last turn in it that no event told of
means that the session's log has failed, and that no more events will come. What a slash
command says (`ui.*`) arrives in its own order and before the command's answer, but may pass an event made just before
it. Every other answer of up to 256 KiB goes ahead of what is waiting, between two pieces if need be, and so does
`aside.close`. A client sends `interrupt`, `answer`, `slash.cancel`, and `stop` behind every call before them that
fits on a line, and ahead of the first one that goes in pieces. An interrupt can overtake a message that way, or go
out while the files of one are uploaded. If the session then has nothing else to stop, the client sends another right
behind those messages, so they are interrupted as in one process, and the first one never waits for them. Calls are
taken in the order they arrive. One that has to wait holds up no other, except that a `send`, `steer`, `queue.send`, or `turn.retry`
waits until the same session or agent has the one before it.

**`state`** is read every 100 ms while a client is connected, since plugins say their statuses and adornments only when
asked. `activity.phase` is `idle`, `working`, or `ended`. A session that is ending is `working` until its hooks have run
and its log is closed. `ended` is the last thing a client is told, after every event, and then the connection closes. One
that closes without `ended` has lost its host. `activity` also has `turn_started_at_ms` while a turn runs, `last_turn`,
how the last one ended, and `standing`: whether the session is `finished`, `empty`, and `used`
([what counts as running](detached-sessions.md#what-counts-as-running)). `permissions` is the mode, the entries, the answers, and where each comes from. `agents` is the
`load` (how many of the tree run and wait) and the `list` that [`/agents`](subagents.md) shows, read at most twice a second and
after each call that changed an agent, and once more when the session has ended. `surfaces` counts the clients that greeted as a
`surface`. The texts in it that a person, a model, or a plugin wrote, such as an agent's task or a glob, are redacted as the
events are, and so is every error that a call is refused with. Names, IDs, and paths are not, there or here.

**A client that does not read.** Past 8 MiB waiting for it, the host reads no more events for that client, holds the
answers that keep their place behind those events, and takes no message back for it. The session's own buffer of 1,024 then runs over: pieces of a reply and
of a command's output are dropped and counted in `lagged`, for the session and each agent apart. Committed events are recovered from the record, and the last
`queue.changed` and `session.attention` are sent again when they were among the dropped. `Client` does its part for a surface that is busy: past 8 MiB
that the surface has not taken, it stops reading, which the host then sees. While a call waits for its answer it reads on,
drops and counts pieces itself, and keeps the rest.

**The end.** Once the session has ended, a client is given the answers it still waits for, the last events, and
`state` with the phase `ended`, and then the connection closes. The host waits at most 5 seconds for all that is slow
about this, such as a command that goes on. It drops the calls that are not answered by then, never the `state`.

**A client that leaves** in the middle of a slash command does not stop it. What the command asks is then answered with
nothing: an empty line, no choice, a closed page. The command counts in `running.slash` until it ends. Its asides stop. A `reload` it asked for also goes on, for the others.

| Error code | Meaning |
|---|---|
| `-32700`, `-32600`, `-32601`, `-32602` | Not JSON (the connection ends), not a call, no such method, wrong parameters |
| `-32010` | Not greeted, or another protocol |
| `-32003`, `-32004`, `-32600` with `data` | The session's own refusal. `data` is its error envelope: `code`, `message`, `hint?`, `retryable`, `status?`. A failure that is not `retryable` is not retried, whatever its class |

The calls for canvases are listed in [canvases](canvases.md#between-a-session-and-a-surface).

## External plugin protocol

What Servo and a [plugin that is a program](plugin-system.md#plugins-that-are-programs) say to each other (`F53`): JSON-RPC 2.0 messages, one on each
line, over the program's standard input and output. Its standard error is kept for the message when it ends, 4 KiB of it. `SERVO_PLUGIN_PROTOCOL`
in its environment has the version of the protocol, which is `1`. Every message is in `protocol/src/plugins.rs`, and `protocol/tests/snapshots/schema/plugins.json`
has their JSON Schemas.

**Servo → plugin**

| Method | Carries | Answered with |
|---|---|---|
| `tool.run` | `call`, `command`, `subcommand?`, and the `arguments` that fit the tool's schema | `text`, `is_error?` |
| `hook.run` | `call`, `subagent?`, and `at`: a `point` with what it is about | `answer`: `continue`, `change` with `text`, or `refuse` with a `reason` |
| `command.run` | `call`, `name`, `args` as they were typed | `{}` |
| `canvas.start` | `name`, and the `input` that a canvas is opened with | `result`, which its page gets. Without a page of its own, `address`, where the program's server has one. `title`, when it is another one |
| `canvas.act` | `name`, `action`, `input`, from the page or the model | `result` |
| `canvas.stop` | `name` of a canvas that was closed | nothing |
| `event` (told) | `event`: `turn.started`, `turn.ended` with a `reason`, `message` with its `text`, `session.ended` | |
| `cancel` (told) | The `call` that nobody waits for any more | |

**Plugin → Servo**

| Method | Does |
|---|---|
| `join` | Says what the plugin adds: `protocol`, `about`, `tools`, `hooks`, `commands`, `canvases`, `providers`, `sandboxes`, `prompt?`. It is the first message, and is answered with the `session` once that is open |
| `session.send`, `session.tell` | Starts a turn with a text, or has the model read it with its next request. The model reads both as the plugin's |
| `session.context`, `session.rename`, `session.log` | Reads the conversation, names the session, and leaves a line or a warning in it |
| `session.context.edit` | Drops, summarizes, pins, or unpins (`op`) the `messages` with these ids in what the model reads from its next request on, as `SessionOps::edit_context` does |
| `status.set` | The plugin's status, which Servo keeps, so that drawing waits for no plugin |
| `ui.ask` | Asks the owner. `answered` is `false` when they declined or nobody is there |
| `ui.print`, `ui.fill`, `ui.pick`, `ui.page` | Only while the slash command with the same `call` runs, on the surface where it was typed |
| `canvas.open`, `canvas.update`, `canvas.close` | Opens one of its [canvases](canvases.md#the-canvas-of-a-plugin), gives its page other data, and closes it |
| `models.ask` | Asks a model beside the conversation, a small one without `model`. The cost counts for the session |
| `shell.run` | Runs a line in the session's sandbox under the owner's permissions, with [the session's commands](plugin-system.md#plugins-that-are-programs). `problem` says why it did not run to its end |
| `agents.start`, `agents.wait`, `agents.send`, `agents.stop` | Agents of the session |
| `store.get`, `store.set` | A JSON value under a key, for the `session`, the `project`, or the `user` |

Servo asks about the [providers](plugin-system.md#plugins-that-are-programs) in `join` with these, each with a `call` that `cancel` ends. They can come before the answer to `join`:

| Request | What the plugin does |
|---|---|
| `provider.ask` | Sends the `request` on, and says each piece of the answer with the notification `provider.part`: text, thinking, or one whole call of a tool. It is answered at the end, with how it ended, the `usage`, and the `problem` if there is one |
| `provider.connect` | For one that `speaks` a format of Servo's: says where the next request goes and with which headers |
| `provider.models` | Lists the models |

A `problem` with a `status` is taken as that HTTP status, one with only a `code` as a refusal, and one with neither as a connection that broke.

These are about the [sandboxes](plugin-system.md#plugins-that-are-programs) in `join`, and can come before the answer to it too:

| Request | What the plugin does |
|---|---|
| `sandbox.open` | Gets a sandbox ready for `at`: the `workspace`, the `temp` folder, the `paths` that commands need, and what the config says of files and the network. It is answered with the `command` that leads into it, and has a `call` that `cancel` ends |
| `sandbox.stop` | Ends the command whose processes have `run` as the variable `SERVO_RUN`. Sent without an `id`, as the next one is, and only when the answer to `sandbox.open` said `stops` |
| `sandbox.close` | Takes the sandbox down. A program with sandboxes has 20 seconds to do that after its input ends, and any other has one second to end |

A refused request has an error with a `message` for whoever reads it. A line that is no message ends the program, and so does one above 64 MiB.
A hook has 60 seconds, and so has a canvas to open or to act. Nothing else has a limit here.
