# AGENTS.md

The `mcp` plugin (`servo-agent-plugin-mcp`): an MCP client. Each configured server
becomes one hosted command, `mcp-<server>`, with the server's tools as subcommands.
The contract is `spec/tech/mcp.md`; the decisions are ADR-0025 and ADR-0026.

## How it fits

- `config.rs` parses and validates the `mcp` block per file and applies precedence
  (nearest file wins whole, losers reported as shadowed). It reads
  `PluginConfig::layers()`, never the merged settings, because core merges objects key
  by key and would build a server neither file wrote.
- `plugin.rs` registers one `McpCommand` per effective server plus the `SessionStart`
  and `SessionEnd` hooks. `register` must stay passive (no connections): the host also
  calls it for listings and throws the registry away.
- `connection.rs` owns one connection per server: started on first use, tool list
  cached until the server says it changed, reconnect with bounded retries on start,
  never a repeat of a tool call that may already have taken effect. A `Starter` makes
  connections so tests can serve MCP from inside the process.
- `client.rs` is the handshake every transport shares (`server/discover`, falling back
  to `initialize`). `stdio.rs`, `remote.rs`, `http.rs`, `sse.rs` are the transports;
  `oauth.rs` is the login flow and the credential store.
- `command.rs`, `args.rs`, `render.rs` are what the model sees: listing, flags
  generated from the tool's input schema, and result printing with exit codes.
- `admin.rs` and `slash.rs` back `servo mcp` (in `cli/src/mcp.rs`) and `/mcp`.

## Constraints and gotchas

- **No TLS feature of rmcp is enabled.** HTTP and OAuth run on the workspace `reqwest`
  0.12 through rmcp's `StreamableHttpClient` and `OAuthHttpClient` traits, so aws-lc and
  OpenSSL stay out of the build. `rmcp`'s `auth` feature still compiles its own
  `reqwest` 0.13 without TLS; nothing calls it. Do not use rmcp's reqwest-typed
  constructors (`OAuthState::new`, `AuthorizationManager::new`).
- `http.rs` is adapted from rmcp 3.16.0 (Apache-2.0); keep the attribution at its top.
- rmcp is pinned exactly (`=3.16.0`): the protocol moves with each release, and
  `preferred_versions` must not be empty or rmcp panics.
- Servers run on the host, outside the executor. Never log or print a resolved secret,
  token, authorization code, or verifier; rmcp logs the code at DEBUG, so keep its target
  at INFO or above in any subscriber you add.
- Secrets in `env` and `headers` are references resolved through `SecretsHandle` when a
  server connects. The handle is empty inside `register`.
- A plugin keeps no process-global state: `/reload` registers again and builds new
  connections, so servers restart on first use afterwards.
- `unsafe_code` is forbidden. Process groups are rmcp's (`process-wrap`).

## Testing

- The shared fixture server lives in `tests/fixture/` and is included by `#[path]` into
  the example binary (`examples/mcp_fixture.rs`), `src/testing.rs`, and `tests/stdio.rs`,
  so unit and integration tests run identical server code. Examples are built by
  `cargo nextest run -p servo-agent-plugin-mcp`; `cargo test --test stdio` alone can run
  a stale example.
- Tests of retries, timeouts, and probe limits use `#[tokio::test(start_paused = true)]`.
  Real-process tests run in real time (the group-kill test takes about three seconds).
- Integration tests rely on `sh` and `ps`.
