# AGENTS.md

The `mcp` plugin (`servo-agent-plugin-mcp`): an MCP client. Each configured server
becomes one hosted command, `mcp-<server>`, with the server's tools as subcommands.
The contract is `spec/tech/mcp.md`; the decisions are ADR-0025 and ADR-0026.

## How it fits

- `config.rs` parses and validates the `mcp` block per file and applies precedence
  (nearest file wins whole, losers reported as shadowed). It reads
  `PluginConfig::extension::<Vec<SettingsLayer>>()`, never the merged settings, because core merges objects key
  by key and would build a server neither file wrote. `ServerDef::definition_sha256()`
  hashes `servo-mcp-server-definition-v1\0` plus the compact JSON of the anchored
  `to_json()` and the names of the variables in it, so every effective field invalidates a project approval when changed.
  `to_json()` takes `ServerDef` apart field by field, so a new field does not compile until it is in it, and the page and
  `servo mcp approve` show what it holds;
  path anchoring must stay before the digest. User-scope entries are always approved;
  project entries need `host.approves("mcp", name, &digest)` for trusted current
  content. `SecretName::owner` says which names config cannot refer to: `mcp/` nowhere, `provider/` and `github/` not in a project.
  `servo secret set` refuses that prefix in `cli/src/secrets.rs`. The store does not,
  because this plugin writes its logins through `SecretStore::set`.
  A worktree that inherits trust is handed its main checkout's approvals, whose
  digests anchor relative paths in the checkout, so `approved_in_checkout` also
  matches the definition anchored there. Changing anchoring changes both.
- `project_file.rs` reads the project root's `.mcp.json`, the lowest layer, in Claude Code's
  shape. What Servo cannot run is skipped with a warning and never stops a start. `${NAME}` is
  filled only when a server connects: the digest, the page, and every message have the text as
  written, and a filled value is never written, shown, or logged.
- `plugin.rs` registers one `McpCommand` per effective approved server plus the
  `SessionStart` and `SessionEnd` hooks; an unapproved project server registers no
  command and starts nothing. `register` must stay passive (no connections): the host also
  calls it for listings and throws the registry away.
- `connection.rs` owns one connection per server: started on first use by default
  (`mcp.<name>.start = "eager"` warms it from `SessionStart`), tool list
  cached until the server says it changed or its `ttlMs` is over, reconnect with bounded retries on start,
  never a repeat of a tool call that may already have taken effect. A server's
  `timeout_s` bounds a tool call and raises the SSE idle limit with it; the config key
  tree in core's `schema.rs` names it too. A `Starter` makes
  connections so tests can serve MCP from inside the process.
- `client.rs` is the handshake every transport shares (`server/discover`, falling back
  to `initialize`, also for a server that `OlderToo` finds to know only older versions), and
  `listen`, which opens the stream for list changes that `2026-07-28` needs. `stdio.rs`, `remote.rs`, `http.rs`, `sse.rs` are the transports;
  `oauth.rs` is the login flow and the credential store.
- `command.rs`, `args.rs`, `render.rs` are what the model sees: listing, flags
  generated from the tool's input schema, and result printing with exit codes. The server's
  instructions are in every listing, and once beside the output of any other first run (`untold`).
- A read-only session (`Invocation::read_only`) may call only a tool its server tags
  `readOnlyHint: true` and not destructive (`unfit` in `command.rs`), or one without a
  `readOnlyHint` that the owner spelled out in an `allow` entry
  (`SessionOps::allowed_by_name`). It reads
  the tags through `Server::current_tools`, never the kept list: a server need not
  announce that a tag changed. It calls through `Server::call_checked`, on the connection
  that listed the tags and no other: one that was made since may have other tags.
- In the permission mode `manual`, `McpCommand::effect` vouches for the same tools, by the
  same function and the current tags. It runs before the call and may be on a connection
  the call does not use, so it only spares a question and refuses nothing. For the others it
  says `CommandEffect::Writes`, so core asks nobody in a read-only session, and `run` has to
  refuse there.
- `views.rs` has the pages that tools bring (MCP Apps), for an app that shows them; the contract is
  `spec/tech/canvases.md#views-of-mcp-servers`. A call from a view is a line like the model's own, which core decides, and
  the command knows it by a token in its environment that is good once. So never trust the line alone for what
  only a view may do. `views/apps.rs` reads what a server declares, and a site that it lets through goes into the
  policy of a frame: what is not plainly a public host name is dropped. `views/store.rs` keeps them in the session's folder.
- `escape.rs` renders all server-originated text for output. Human prose keeps
  newline and tab and spells other controls, DEL/C1, and bidi formatting as
  `\u{...}`; serialized JSON uses `escape_json` (`\uXXXX`) so it stays valid
  and parses to the original values. One-line fields and table cells flatten
  first, Markdown fences outrun any backtick run, and the OAuth prompt escapes
  its announcement but opens the real URL. Do not add a display path that
  formats a server name, description, schema, result, stderr line, or error
  without these helpers.
- `offers.rs` is what a server lists besides tools: prompts and resources. A `Shelf` keeps it per
  definition digest in `cache/mcp/` of Servo's home, without contents, and follows the server's list
  changes for as long as a connection is up. `prompts.rs` makes slash commands of the prompts
  (`SlashCommandSource`). They are asked for often, so it answers from the shelf and never waits for a server.
  Resources are for the model, which reads them through the server's command, so none is an `@` name;
  `resources.rs` writes the text of one, and the block for one that a prompt holds.
- `screen.rs` is the page of bare `/mcp`: `screen/listing.rs` says what it shows, `screen/adding.rs` asks
  the steps. `changes.rs` makes every change that `/mcp` offers, typed or on the page, and applies it to the
  session. The page must not show a value of a header or of a variable whose name looks like a secret's.
- `admin.rs` holds the operations behind `servo mcp` (in `cli/src/mcp.rs`) and
  `/mcp` (`slash.rs`); `surface.rs` holds the flags and wording both use.
  Unapproved servers are `needs approval` (`needs_approval` in JSON), are not probed
  or started, and `tools`/`login` fail with a hint: `servo mcp approve` in a terminal, the page in a
  session. There is no `/mcp approve`, because a person approves only after seeing the definition.
  Approval is refused under `SERVO_BASH` alongside `add`, `rm`, and `login`.

## Constraints and gotchas

- **Working directory is scoped.** User-scope stdio servers run in the neutral
  Servo home (`SERVO_HOME`, else `~/.servo`), which must exist; they ignore the
  session/caller cwd unless an explicit `cwd` is set. Project-scope servers use
  the session or caller cwd. Relative `command` and `cwd` values from a config
  layer are anchored to that layer's file and lexically normalized before
  startup; do not re-resolve them against the runtime cwd. `resolve()` receives
  the host context through `PluginConfig::host()`; tests must supply a real
  neutral directory or use project scope.
- **`roots` is advisory.** When a project root is known, `Handler` advertises
  the roots capability and answers `roots/list` with a `file://` URI for that
  root. A server of `2026-07-28` asks for them as input that a request needs, which
  `Server::settle` in `connection.rs` answers from the same `client::roots`. rmcp's roots
  helpers are deprecated by SEP-2577.
- **No TLS feature of rmcp is enabled.** HTTP and OAuth run on the workspace `reqwest`
  0.12 through rmcp's `StreamableHttpClient` and `OAuthHttpClient` traits, so aws-lc and
  OpenSSL stay out of the build. `rmcp`'s `auth` feature still compiles its own
  `reqwest` 0.13 without TLS; nothing calls it. Do not use rmcp's reqwest-typed
  constructors (`OAuthState::new`, `AuthorizationManager::new`).
- `http.rs` is adapted from rmcp 3.16.0 (Apache-2.0); keep the attribution at its top.
- rmcp is pinned exactly (`=3.17.1`): the protocol moves with each release, and
  `preferred_versions` must not be empty or rmcp panics.
- Servers run on the host, outside the executor. Never log or print a resolved secret,
  token, authorization code, or verifier; rmcp logs the code at DEBUG, so keep its target
  at INFO or above in any subscriber you add.
- Secrets in `env` and `headers` are references resolved through `SecretsHandle` when a
  server connects. The handle is empty inside `register`.
- A plugin keeps no process-global state: `/reload` registers again and builds new
  connections, so servers restart on first use afterwards. A reload registers the same `Mcp` instance, and its
  `Hub` remembers the `Setup` that the session goes by. For `Registering::Changed`, `Connections::after` takes over each
  `Server` whose entry is the same. `Registry::on_used` makes the new setup the one in use, and only then does `retire` stop
  the rest, and each project server that was started in another sandbox than the one that holds now. A reload can fail before
  that, so stop and replace nothing in `register`.
- `Link` in `connection.rs` is the one state of a server: down, failed, or up with its tools. Do not add a field beside it that
  can disagree with it.
- `unsafe_code` is forbidden. Process groups are rmcp's (`process-wrap`).

## Testing

- The shared fixture server lives in `tests/fixture/` and is included by `#[path]` into
  the example binary (`examples/mcp_fixture.rs`), `src/testing.rs`, and `tests/stdio.rs`,
  so unit and integration tests run identical server code. Examples are built by
  `cargo nextest run -p servo-agent-plugin-mcp`. Like a real server, it tells a client of
  `2026-07-28` of a change only on a stream that the client opened, and `speaking` makes it as
  old as any one version; `cargo test --test stdio` alone can run
  a stale example.
- Tests of retries, timeouts, and probe limits use `#[tokio::test(start_paused = true)]`.
  Real-process tests run in real time (the group-kill test takes about three seconds).
- Integration tests rely on `sh` and `ps`.
