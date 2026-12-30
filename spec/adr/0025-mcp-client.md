---
type: Architecture Decision Record
title: "ADR-0025: MCP through rmcp, with host-run servers and configuration as the trust boundary"
description: The mcp plugin speaks MCP through rmcp over the workspace HTTP client, runs servers on the host outside the sandbox, gates them by config scope and project trust, and may write trusted project config.
tags: [spec, adr, mcp]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-17T00:00:00Z" }
---

# ADR-0025: MCP through rmcp, with host-run servers and configuration as the trust boundary

**Status**: Accepted
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0015](0015-macos-containment-policy-and-egress.md)
**Amended by**: [ADR-0127](0127-project-mcp-json-interoperability.md) · [ADR-0153](0153-a-projects-programs-run-as-commands-do.md)

## Context

`F50` connects Servo to MCP servers over stdio, Streamable HTTP, and the legacy
HTTP+SSE transport, with OAuth for remote servers.
[ADR-0001](0001-single-bash-tool-progressive-disclosure.md) already fixed the
model-facing shape: one `mcp-<server>` command per server. Four questions were
open: which protocol implementation, where server processes run, what makes a
configured server trustworthy, and whether a config writer may touch project
files, which [ADR-0011](0011-config-shape-and-trust.md) forbade.

The protocol has moved quickly. Servers in use speak `2024-11-05` through
`2025-11-25` through an `initialize` handshake, and `2026-07-28` replaced that
handshake with stateless `server/discover`. A client has to speak both.

The `Executor` contract merges a child's stdout and stderr into one stream,
because the transcript interleaves them. MCP's stdio transport needs stdout to
carry only JSON-RPC.

## Decision

### Protocol: rmcp over the workspace HTTP client

The plugin depends on `rmcp` (the official SDK) with default features off and
`client`, `transport-child-process`, `transport-streamable-http-client`, and
`auth`. Its `Auto` lifecycle tries `server/discover` and falls back to
`initialize`, covering every revision from `2024-11-05` to `2026-07-28`.

None of rmcp's TLS features is enabled. The plugin implements rmcp's
`StreamableHttpClient` and `OAuthHttpClient` traits on the workspace `reqwest`
0.12 client, which is rustls with compiled-in roots and ring, so no aws-lc,
OpenSSL, or system certificate store enters the build. `auth` still compiles
`reqwest` 0.13 without TLS; nothing calls it.

rmcp removed its legacy SSE client, so the plugin carries its own: a stream and
sink pair over `reqwest` 0.12 and `sse-stream`, refusing a POST endpoint on
another origin than the stream.

### Server start is lazy unless config says eager

A server connects the first time a command, listing, or status check needs it.
`mcp.<name>.start` may be `"eager"` to connect in the background when the
session begins, which the `SessionStart` hook starts without blocking the
session. Starting every configured server eagerly spent process and network
startup on sessions that never used most servers; lazy is the default, and an
eager server is the exception a person opts into per definition. `start` is
part of the effective definition digest, so changing it invalidates a project
approval.

### Servers run on the host

A stdio server is started by the plugin with `tokio::process`, in its own
process group, not through the session's executor. Remote requests leave from
the host, not through the egress broker. The sandbox therefore does not contain
an MCP server, and `sandbox.network` does not govern its traffic.

A user-scope stdio server runs in a neutral working directory, not in whichever
project the session happens to open: `SERVO_HOME` when set, otherwise
`$HOME/.servo`. The directory must exist and the connection fails with a hint
naming `SERVO_HOME` otherwise. A server may opt in to a directory with `cwd`;
an absolute `cwd` is used as written and an unanchored relative one is joined
to the session or caller directory. Project-scope stdio servers run in the
session or caller directory by default, and an explicit relative `cwd` in a
config file is anchored to that file's directory. Relative `command` paths are
likewise anchored to the defining config file and lexically normalized, while
bare names stay on `PATH` and absolute paths are unchanged. Anchoring stops a
trusted definition from resolving differently with the caller's directory and
from inheriting the neutral user cwd.

When a project root is known, the client advertises the `roots` capability and
answers `roots/list` with a `file://` URI for that root. `roots` is advisory
protocol information for servers that ask, not a sandbox or permission grant.

### Configuration is the trust boundary

A server runs because a person put it in config:

- User config is the user's own.
- Project `mcp` entries are plugin entries, so they need the project trust grant
  of [ADR-0017](0017-project-trust-store.md) for their current content. Trust
  makes the definitions loadable; each server also needs an approval for its
  exact effective definition before it is loaded, probed, or started. Approval
  is stored in the trust store (schema version 2's optional `approvals`, keyed by
  root, plugin, and entry) with the SHA-256 of
  `servo-mcp-server-definition-v1\0` followed by the compact JSON of the
  path-anchored definition, covering every effective field (name, transport,
  command, args, env, cwd, url, insecure, headers, OAuth settings, and
  description). Any definition change changes the digest and invalidates the
  approval; granting trust retains approvals, revoking trust removes the root's
  approvals, and an approval is consulted only while the root is trusted for its
  current content. User-scope servers are always approved. Unapproved project
  servers are not registered as commands, not started or logged in, and appear
  as `needs approval`; `servo mcp approve <name>` records an approval, refusing
  an untrusted project, an unknown name, or a user-scope server.
- Secrets reach a server only through `{ "secret": "<name>" }` references in
  `env`, `headers`, and `oauth.client_secret`, resolved from the secret store at
  connect time; a reference name starting `mcp/` is refused because that prefix
  is reserved for OAuth credentials, which are stored as the secret
  `mcp/<server>`.
- The agent is kept from adding or approving one: `servo mcp add`, `rm`, `login`,
  and `approve` are refused under `SERVO_BASH`, and, amending
  [ADR-0015](0015-macos-containment-policy-and-egress.md),
  the `macos` executor write-protects every `.servo.json` under the working
  directory and from the project root down to it. Without that, a sandboxed command
  in a trusted project could write a server definition and have it run unsandboxed
  after `/reload`. The protection is defense in depth, not the boundary: Seatbelt
  checks the path being created, so a command can build a tree outside the workspace
  and rename it in (the existing `.git` protections share this limit). The
  per-server exact-definition approval keeps a renamed-in definition from running
  without the person approving it, so this limit no longer decides whether a
  planted server executes.

### Remote URLs need TLS unless the person opts in

`http` and `sse` servers require an `https` URL. A plain `http` URL is refused
at config load and on `/mcp add`, even for loopback, unless the server sets
`insecure: true` (or `servo mcp add --insecure`), because cleartext MCP traffic
carries tokens and tool data. The flag is an explicit per-server decision, not a
trust or loopback shortcut.

### Config writers may write trusted project config

Amending [ADR-0011](0011-config-shape-and-trust.md): `servo mcp add --scope project`
and `servo mcp rm --scope project` (and their `/mcp` forms) write the trusted
project's `.servo.json` with the same JSONC-preserving, locked, atomic edit used
for user config. Every other writer (`servo config`, [ADR-0023](0023-config-commands-and-overrides.md))
still targets user config only, and an untrusted project is never written.

## Alternatives Considered

### rust-mcp-sdk 2.x

- **Pros:** Stdio, Streamable HTTP, and legacy SSE client transports built in.
- **Cons:** Speaks only `2026-07-28`; its own tests reject a `2025-11-25` server.
- **Why rejected:** It cannot reach most servers in use.

### rust-mcp-sdk 1.x

- **Pros:** All three client transports built in, on the same `reqwest` 0.12 as
  the workspace.
- **Cons:** Capped at `2025-11-25`, so `2026-07-28`-only servers are out of reach;
  its client OAuth sits behind a feature that builds `jsonwebtoken` with aws-lc, a
  C library.
- **Why rejected:** A client that cannot follow the protocol forward, and a C
  dependency for OAuth.

### A hand-written client

- **Pros:** No new protocol dependency.
- **Cons:** Servo would own version negotiation for two handshakes and the OAuth
  flow (metadata discovery, client registration, PKCE, refresh), the most
  security-sensitive part.
- **Why rejected:** The official SDK tracks the protocol; the legacy SSE
  transport is the only piece it lacks.

### Run servers through the executor

- **Pros:** The sandbox would contain a server like any command.
- **Cons:** Needs a separate stderr in the `Executor` contract; servers that call
  remote APIs fail under the default network policy unless every host is
  allowlisted; the egress broker covers proxy-aware HTTP only.
- **Why rejected:** MCP servers are configured programs the user chose, as in
  other harnesses; configuration and trust gate them, and the sandbox protects the
  configuration.

### Keep project config read-only to writers

- **Pros:** No writer ever touches a checked-in file.
- **Cons:** `servo mcp add` could not add a project server, the one place a team
  shares them.
- **Why rejected:** The owner chose parity with user scope, limited to trusted
  projects and to `mcp` entries.

## Consequences

- **Easier:** MCP servers of any current protocol revision and transport work
  with one command each, and a session starts only the servers it uses unless
  config opts into eager starts; the build stays free of C TLS stacks.
- **Harder:** A trusted project's servers run with the user's full rights; a
  compromised server is not contained. The plugin maintains two HTTP client trait
  implementations and a legacy transport against rmcp's API.
- **Follow-ups:** `F50` (`S134`-`S136`, `S241`, `S306`-`S308`, `S357`, `S465`-`S467`);
  [ADR-0026](0026-publish-the-mcp-plugin.md) publishes the plugin.

## Revisit When

- The executor contract gains a separate stderr stream and a network policy
  that suits API clients, making a contained server practical.
- rmcp drops the `initialize` fallback, or the ecosystem stops serving
  `2025-11-25`.
- Legacy SSE servers disappear.

## Related

[ADR-0001](0001-single-bash-tool-progressive-disclosure.md) · [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0017](0017-project-trust-store.md) · [ADR-0023](0023-config-commands-and-overrides.md) · [ADR-0026](0026-publish-the-mcp-plugin.md) · [Tech spec: MCP client](../tech/mcp.md)
