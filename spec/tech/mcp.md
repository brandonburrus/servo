---
type: Technical Spec
title: MCP client
description: "The mcp plugin: server configuration and scopes, the mcp-<server> commands, stdio, Streamable HTTP, and legacy SSE connections, OAuth, their prompts and resources, and the servo mcp and /mcp surfaces."
tags: [spec, tech, plugins, mcp]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-17T00:00:00Z" }
---

# MCP client

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F50`) · **Decisions**: [ADR-0001](../adr/0001-single-bash-tool-progressive-disclosure.md), [ADR-0025](../adr/0025-mcp-client.md), [ADR-0026](../adr/0026-publish-the-mcp-plugin.md)

The `mcp` plugin (`servo-agent-plugin-mcp`) connects Servo to Model Context
Protocol servers. Each configured server becomes one command, `mcp-<server>`,
and its tools are subcommands, so the command index grows by one line per
server rather than one tool definition per capability
([ADR-0001](../adr/0001-single-bash-tool-progressive-disclosure.md)). The model
never sees an MCP tool schema until it asks for one. A server's prompts become slash commands of the person,
and the model can read its resources ([below](#prompts-and-resources)).

The plugin speaks MCP through `rmcp`, the official Rust SDK, and negotiates any
protocol revision from `2024-11-05` through `2026-07-28`. Servers run on the
host, outside the executor and its sandbox; the trust boundary is the
configuration that names them ([ADR-0025](../adr/0025-mcp-client.md)).

## Configuration

Servers live under the top-level `mcp` plugin entry, keyed by server name:

```jsonc
{
  "mcp": {
    "servers": {
      // stdio: Servo starts the program and speaks MCP on its stdin and stdout.
      "github": {
        "command": "github-mcp-server",
        "args": ["stdio"],
        "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": { "secret": "github-pat" } },
        "description": "GitHub issues, pull requests, and code search."
      },
      // Streamable HTTP, with OAuth when the server asks for it.
      "linear": { "type": "http", "url": "https://mcp.linear.app/mcp" },
      // Legacy HTTP+SSE (protocol 2024-11-05), with a static header.
      "legacy": {
        "type": "sse",
        "url": "https://example.com/sse",
        "headers": { "X-Api-Key": { "secret": "legacy-key" } }
      }
    }
  }
}
```

| Key | Type | Applies to | Meaning |
|---|---|---|---|
| `type` | `"stdio"` \| `"http"` \| `"sse"` | all | Transport. Optional; `stdio` when absent. `http` is Streamable HTTP; `sse` is the legacy HTTP+SSE transport. |
| `command` | string | stdio, required | Program to start, resolved on Servo's `PATH` when bare, or anchored to the defining config file's directory when relative. |
| `args` | array of strings | stdio | Arguments, passed unchanged. Default `[]`. |
| `env` | object of string → value | stdio | Variables added to the server's environment. |
| `cwd` | string | stdio | Directory to start in. Absolute values are used as written; an anchored relative value resolves against the defining config file's directory; an unrooted relative one joins the session or caller directory. |
| `url` | string | http, sse, required | `https` URL of the MCP endpoint (`http`) or the SSE stream (`sse`). A plain `http` URL is accepted only with `insecure`. |
| `insecure` | boolean | http, sse | Default `false`. When `true`, allows a plain `http` `url`. It is an explicit opt-in, required even for loopback addresses. |
| `headers` | object of string → value | http, sse | Headers sent with every request. `Accept`, `Content-Type`, `Mcp-Session-Id`, `Mcp-Protocol-Version`, and `Last-Event-Id` are refused. |
| `oauth` | object | http, sse | Optional pre-registered OAuth client: `client_id` (string), `client_secret` (a secret reference only), `scopes` (array of strings), `callback_port` (integer 1024-65535). |
| `description` | string | all | The command's index summary, sixty words at most. Default: `Call tools on the <name> MCP server; run mcp-<name> to list them.` |
| `start` | `"lazy"` \| `"eager"` | all | When the session starts the connection. Optional; `lazy` when absent, so a server starts the first time a command, listing, or status check needs it. `eager` starts the connection in the background when the session begins. |
| `timeout_s` | integer | all | Seconds one tool call may run before the connection is dropped. Optional; a whole number above zero, 120 when absent. A remote server's SSE idle limit grows with a longer value. The `mcp-<name>` command also ends at its `bash` call's own timeout. A project file may set it under the server's approval, and a change applies after `/reload`. |

A **value** in `env` or `headers` is either a plain string or a secret reference
`{ "secret": "<name>" }`, resolved from the secret store when the server
connects. Secret values never live in config, and a resolved value is redacted
from model-visible text like any other secret the process has read. A reference
to a missing secret fails that server's connection with a hint naming
`servo secret set <name>`; with the `secrets` plugin disabled, every reference
fails the same way. `oauth.client_secret` accepts only a reference. Whose a secret is
follows from its name (`SecretName::owner` in the SDK). A reference to one that starts
`mcp/` is refused: that prefix is reserved for the plugin's stored
OAuth logins, and `servo secret set` refuses it too. A project's file cannot name one that starts
`provider/` or `github/` either: those are the owner's logins to a provider and to GitHub.

**Names.** A server name matches `^[a-z][a-z0-9]*(-[a-z0-9]+)*$` and is at most
28 characters, so `mcp-<name>` is a valid command name of at most 32.

**Validation.** Unknown keys, a key that does not apply to the server's `type`,
a missing required key, an empty or non-string `cwd` on a non-stdio server, a
URL that is not `http` or `https` (including an `http` URL without
`insecure: true`), a non-boolean `insecure`, and a refused header are config
errors in the standard `error:`/`hint:` shape, naming the file and the key
path. Relative `command` and `cwd` values are anchored to the defining config
file's directory and lexically normalized (`./` and `..`), while bare commands
remain `PATH` lookups and absolute paths stay unchanged. Each layer's `mcp`
block is checked on its own, before precedence is applied.

### Scopes and precedence

A server is defined in **user** config, in **project** config, or in the project root's `.mcp.json` or `.cursor/mcp.json`:

- **User:** `SERVO_CONFIG`, else `$SERVO_HOME/config.json`, else
  `~/.servo/config.json`, over the shared `~/.agents/servo.json` when it exists.
- **Project:** the `.servo.json` files from the project root to the working
  directory. Project `mcp` entries are plugin entries, so they need a project
  trust grant (`F37`, [ADR-0017](../adr/0017-project-trust-store.md)) exactly as
  every other plugin entry does: headless surfaces and the CLI refuse with the
  `servo trust grant` hint, and the TUI asks. A project the person declines
  contributes no servers. A trusted project's server must also be approved by
  its exact effective definition: an unapproved server is not loaded or
  started, and registering the plugin leaves it out entirely. `servo mcp
  approve <name>` records an approval for the exact SHA-256 of the anchored
  definition (all effective fields, including transport, command, args, env,
  cwd, url, insecure, headers, OAuth settings, description, `timeout_s`, and `start` when
  eager) and of the variables that Servo fills in it, in the trust
  store. The digest, what the approval shows, and what `add` writes come from one JSON form, so no
  field can be in one and not in another. Any change to the definition changes that digest and invalidates the
  approval; a trust grant is required for the current content before approving.
  A linked worktree that qualifies to inherit its checkout's trust also has the
  checkout's approvals, a relative `command` or `cwd` matched as it anchors in
  the checkout and run as it anchors in the worktree
  ([ADR-0072](../adr/0072-linked-worktrees-inherit-trust.md)).
  User-scope servers are always approved.
- **Project `.mcp.json`** ([ADR-0127](../adr/0127-project-mcp-json-interoperability.md)): the project
  root's `.mcp.json`, in Claude Code's shape, comes after every Servo config. The
  root is the git repository root, or the workspace alone outside a repository.
  The file is a JSON object whose `mcpServers` map holds the servers:
  - **Fields.** `type` is `stdio`, `http`, its alias `streamable-http`, or `sse`; it
    defaults to `stdio`, and a `url` with no `type` is `http`. `timeout`, in
    milliseconds, is read as `timeout_s`, rounded up, and `oauth.clientId` and
    `oauth.callbackPort` as `client_id` and `callback_port`. `oauth.scopes` can be one
    string with spaces between the scopes. The fields of an
    `mcp.servers` entry are read too, secret references included. Relative `command`
    and `cwd` anchor to the project root.
  - **What Servo cannot use never stops a start.** Any other field is ignored with a
    notice. A server with `headersHelper`, another transport, or a wrong value is
    skipped with a warning that names it and says why, and a malformed file gives a
    warning and no servers. The rest load.
  - **Names.** Capitals, dots, and underscores become lower case and hyphens, and
    Servo config overrides and approves a server by that name. Of two that then
    meet, the first in the file stays and the other is skipped with a warning.
  - **Variables.** `${NAME}` and `${NAME:-default}` in `command`, `args`, `env`,
    `url`, and `headers` are filled from the environment, else from the default, when
    the server starts; `CLAUDE_PROJECT_DIR` is the project root. The checks of a URL,
    a path, and a header run on the filled value. A server with a variable that has no
    value does not start, and says which. A filled value is never written, shown, or
    logged.
    The owner's own config has its variables filled in the same way, and a `.servo.json`
    does not.
  - **Trust and approval.** It is project scope: without the trust grant it
    contributes no servers, and each server still needs its own exact-definition
    approval. The approval shows the definition unfilled and names each variable, and
    any change to that text invalidates it. A root with a `.mcp.json` counts as one
    with project config, so the [trust question](surfaces.md#trust-question) is asked
    for it outside a repository too. A headless run in an untrusted project goes on
    without its servers, and a warning names the file and `servo trust grant`.
  - **Writes.** Servo never writes it: `add`, `rm`, `enable`, and `disable` touch only
    `.servo.json` ([surfaces](#surfaces)). `servo mcp ls` names `.mcp.json` as
    the source.

- **Project `.cursor/mcp.json`** ([other harnesses](other-harnesses.md#mcp-servers)): read from the same root by the same rules, for
  trust, approval, and writes too. `${env:NAME}` is `${NAME}`, `${workspaceFolder}` the project root, and `${userHome}` the home directory.

When the same name is defined in more than one file, the **nearest** definition
wins whole: a project file nearer the working directory beats a farther one,
every project `.servo.json` beats user config, user config beats the project
root's `.mcp.json`, and `.cursor/mcp.json` is the lowest source. Definitions are never
merged field by field. Every losing definition is reported as `shadowed` with
the file that won, by `servo mcp ls` and `/mcp ls`.

A `-c` override on the command line is the nearest layer of all, in user scope with
the source `-c`: it wins whole for a name it defines, so it must give a complete
server entry rather than one field of an existing one.

[Servers that an editor sends](editors.md#mcp-servers-from-the-editor) are for one session, in user scope and with no file. A server
in any config file, `.mcp.json` included, or from `-c` wins over one of the same name. Loopback `http` needs no `insecure` there.

The plugin reads each layer through `PluginConfig::extension::<Vec<SettingsLayer>>()`
rather than the merged settings, because core merges objects key by key and a merge would build a
server neither file wrote.

## The `mcp-<server>` command

Each effective server registers one hosted command. Its index line is the
server's `description`.

```text
mcp-<server>                              list the server's tools
mcp-<server> --help                       the same list, with usage
mcp-<server> --all                        list every tool, past the listing cap
mcp-<server> --grep <pattern>             list the tools whose name or description matches
mcp-<server> <tool> --help                the tool's description and flags
mcp-<server> <tool>                       call with no arguments ({})
mcp-<server> <tool> --json '<object>'     call with a JSON object
mcp-<server> <tool> --json -              call with a JSON object read from stdin
mcp-<server> <tool> --<property> <value>  call with top-level scalar properties
```

**Listing.** One line per tool, sorted by name: the tool name, two spaces, and the
first line of its description cut to 100 characters. At most 40 tools are printed,
then the count left out and the `--grep` and `--all` hints; `--all` prints every
tool, alone or beside `--grep`. `--grep` matches a substring of a name or
description, ignoring case. When it matches nothing, up to five close names follow
(Jaro-Winkler similarity of 0.8 or more against a name or one of its words), or,
when none is close, the `--all` hint. Above the list, one line
names the server, its transport, and the tool count, and a usage block follows
`--help`. The listing needs a live connection; `--help` is answered by the
plugin through `Command::help` rather than the static `CommandSpec::help`.

**Instructions.** What the server says about how to use it as a whole (`instructions` of
its answer to the handshake) costs nothing until the server is used. The listing and `--help` always
have it, between the line about the server and the tools, under `Instructions from the server:`, whole, each
line indented and escaped like other [server text](#the-mcp-server-command). When another run is the first of a session, such as
a call, a tool's help, or a `--grep`, it goes to stderr after the output, so that a program that reads the
output gets only that, cut at 2,000 characters with a line that names `--help`. It is printed there once,
and again only when the server's text has changed.

**Read-only agents.** The sandbox does not hold every server, so in a session with no write
access to its project ([read-only agents](subagents.md#read-only-agents)) the tool's
tags decide. Before a call Servo asks the server for its tools again, because a server
need not say that a tag changed, and calls the tool on the connection that listed it. If that
one has closed since, nothing is called. The tool runs only when it is tagged
`readOnlyHint: true` and not `destructiveHint: true`, or when it has no `readOnlyHint` and an `allow`
entry of the owner [spells it out](permissions.md#how-a-command-is-decided). Any other is refused with
exit code 2, naming the tool and the tag that refused it, or the entry that would open it. A tool whose name an
entry cannot spell out, such as one with a space or a `*`, is refused without that hint. The
listing and `<tool> --help` still work: the listing asks for the tools again too, and puts
`[refused]` before the description of each tool that cannot be called. A tool whose only entry names
arguments (`mcp-github search_issues --query *`) keeps the mark, since only a call shows whether the entry covers it.

**Tool help.** The tool's title (when set), its full description, and the
generated property flags with their types and which are required. The input JSON
Schema is pretty-printed only when some property is not reachable by a flag, so
it does not repeat the flags.

**Arguments.**

- `--json` takes a JSON object; anything else is a usage error. `--json -` reads
  the object from stdin and is a usage error when nothing was piped.
- `--<property> <value>` and `--<property>=<value>` set a top-level property whose
  schema type is `string`, `integer`, `number`, or `boolean`, or an `enum` of
  those. Values are converted by type: strings verbatim, integers and numbers
  parsed, booleans `true` or `false`. A property whose schema allows several of
  those types takes the first that parses, in that order from the most specific.
  Other properties (objects, arrays, untyped) are reachable only through `--json`.
- `--json` and property flags cannot be combined. A repeated flag, an unknown
  property, or a value that does not convert is a usage error that lists the
  accepted flags.
- Arguments are not validated against the schema beyond these conversions; the
  server validates them.

**Output.** Content blocks print in order:

| Block | Printed as |
|---|---|
| `text` | The text with unsafe characters spelled, keeping newline and tab. |
| embedded text resource | Its text with unsafe characters spelled, keeping newline and tab. |
| `image`, `audio`, embedded blob resource | One compact JSON line with the block's fields, the base64 payload replaced by `"<N bytes elided>"`. A binary payload is no use through a shell and would spend the context. The model [sees the pictures](pictures.md#pictures-from-mcp-servers) beside the output, and the line says which is which, or why one is not shown. |
| `resource_link` | One compact JSON line with the block's fields. |

`structuredContent` prints as pretty JSON, but only when no `text` block was
printed: servers are asked to mirror structured results as text, and printing
both would spend the context twice.

A call, a prompt, or a resource that the server answers with requests for input is sent again with
the answers and the server's state, for at most ten rounds. An elicitation goes through
[MCP elicitation](plugin-system.md#hooks), to a hook, the owner, or the no-owner
policy, and the time the owner takes does not count against the call's
timeout. A request for the [roots](#connections) gets them. An answer with only a state is a
request to ask again, after 0.1 seconds and then twice as long each time, up to 3.2. Servo does not
answer sampling requests, or poll asynchronous task results. A request that needs any other input, or still needs
input after the last round, fails with exit code 1 and names the kinds requested
(`sampling`, `elicitation`, `roots`, or opaque state); a task response fails with
the task id and status. Neither is
retried automatically, and a task may still be running on the server. Any
response variant other than a completed result, input-required, or task fails as
unrecognized without repeating the call.

**Rendering server text.** Names, titles, descriptions, schema labels, results,
stderr tails, error details, scopes, and authorization URLs are server data and
reach a terminal only through `escape.rs`. Human text spells controls other than
newline and tab, DEL and C1 controls, and bidirectional formatting characters
(U+202A–U+202E, U+2066–U+2069) as `\u{...}`: newline and tab survive inside
multi-line prose and are folded with other whitespace in one-line fields,
statuses, table cells, and errors. Serialized JSON, including result blocks,
`structuredContent`, `--help` schemas, and `ls`/`tools --json`, instead spells
those characters with JSON `\uXXXX` escapes so the document stays valid JSON and
parses to the original values. A Markdown fence around `/mcp tools` output is
longer than every backtick run in it, and table cells escape pipes and wrap
server names and source paths in dynamically sized inline code spans. The OAuth
login prompt escapes server text and the authorization URL's control characters.
The URL is shown to the person (terminal output or the interactive frontend's
command block) and is not written to the session transcript, sent to the model,
or logged.

**Exit codes.**

| Code | When |
|---|---|
| `0` | The call returned a result without `isError`. |
| `1` | The result set `isError` (its content goes to stderr), the server returned a JSON-RPC error, the server could not be reached or started, or it needs authorization. The message names the server and tool; a failed start includes the last lines the server wrote to stderr. |
| `2` | Usage: an unknown tool (with a hint to run `mcp-<server>`), a bad flag, or invalid JSON. Also a tool that a read-only session may not call. |

A server that needs authorization fails with:

```text
error: mcp server `<name>` needs authorization
hint: run `servo mcp login <name>` in a terminal, or `/mcp login <name>`
```

The model cannot run either: login is interactive. A server that answers `401` after the connection was made
gets the same message. One that answers that the login lacks scopes (`insufficient_scope`) fails with their names and the
hint to add them to `oauth.scopes` and log in again.

## Connections

The plugin keeps one connection per effective server for a session. A child session
registers its own plugin set, so it starts its own servers rather than sharing the
parent's ([ADR-0005](../adr/0005-process-per-session.md)).

- **Start.** A server is lazy by default: no server is connected and no stored
  credential is read at session start, and the first command, listing, or status
  check connects it. A server with `start: "eager"` connects in the background
  from the `SessionStart` hook, which returns at once. A command whose server is
  connecting waits for it. A connection that does not finish its handshake within
  30 seconds fails. Commands registered after a `/reload` connect on first use.
  The `SessionStart` hook records the session directory, and `SessionEnd` shuts
  connections down.
- **Negotiation.** The client first tries `server/discover` (protocol
  `2026-07-28`) and falls back to `initialize` (`2025-11-25` down to
  `2024-11-05`), as rmcp's `ClientLifecycleMode::Auto` does. A server that knows
  `server/discover` and names only older versions gets `initialize` too.
- **stdio.** The program runs with Servo's environment plus `env`, in its own
  process group, with stdin and stdout carrying MCP. Its working directory is
  `cwd` when set (absolute as written, anchored relative against the defining
  config file, unrooted relative against the session or caller directory).
  Otherwise a user-scope server uses the neutral Servo home directory
  (`SERVO_HOME`, else `~/.servo`), which must exist, and a project-scope server
  uses the session or caller directory; a session's announced working directory
  replaces the caller's for project scope. A missing neutral directory fails the
  connection with a hint to set `SERVO_HOME` or `HOME`. Its stderr is read in
  bounded chunks: each line keeps at most 4096 bytes followed by a truncation
  marker, invalid UTF-8 is replaced lossily, and the last 20 lines are kept to
  explain a failed start or a connection that closed during a request. When
  `SERVO_HOME` is known, the child's process group and the start identities of
  both the child and the Servo process are recorded under
  `SERVO_HOME/mcp/pids` (directory `0700`, record `0600`). At the next session
  start, records whose owning Servo process is gone (including a reused owner
  PID with a different start identity) and whose group still belongs to the
  recorded child get `SIGTERM`, then `SIGKILL` after 250 ms; a reused child
  number is never signaled. A program that cannot be started, or that exits
  during the handshake, is not retried.
- **Roots.** When the host supplies a project root, the client advertises the
  `roots` capability and answers a request for them, alone or as input that a call needs, with a `file://` URI for that
  root. It is advisory context for a server that asks, not a filesystem
  confinement or an access grant.
- **Streamable HTTP.** Requests go through the workspace HTTP client (rustls with
  compiled-in roots), with `headers` and, when logged in, a bearer token. TCP
  connects are limited to 15 seconds, and keepalive probes start after 30 seconds
  of silence, repeat every 15 seconds, and give up after three; there is no total
  request timeout. An SSE response body (streamable HTTP or legacy SSE) that sends
  no bytes for 120 seconds, or for the server's `timeout_s` when that is longer,
  ends with an idle error, so a half-open stream cannot
  hold a connection open forever. An expired MCP session is re-initialized. Only
  same-origin 307 and 308 redirects are followed, at most 10, so headers never
  leave the server's origin. A JSON reply or one SSE event over 16 MiB fails the
  request.
- **Legacy SSE.** The client opens the SSE stream at `url`, waits up to 15 seconds
  for the `endpoint` event, and posts JSON-RPC messages to that endpoint; replies
  arrive on the stream. An endpoint on a different origin than `url` is refused as a
  failure retrying will not fix, so a server cannot redirect the client's headers
  elsewhere. No redirects are followed. The bearer token is asked for on every
  request, so a login that expires during a long session is refreshed.
- **Reconnect.** A connection that is found closed before a request (the process
  exited or the stream ended while idle) is dropped and made again. A start that
  fails in a way worth retrying (a remote server that is not answering yet) is tried
  again up to three times, after 0.5, 1, and 2 seconds, within 75 seconds for the
  whole attempt, then fails the request. The failure is remembered for 5 seconds, and so is that of any
  attempt that took 5 seconds or longer, such as a handshake that never ends, so
  callers queued behind it fail at once; a request after that starts a fresh cycle,
  so a server that recovers is picked up without a reload. A tool call that has no result after the server's `timeout_s` (120 seconds
  unless set) or a tool listing after 60 seconds drops the connecting generation and fails with a reconnect hint. The time in which
  the owner has a question of that connection to answer is not counted. When a call is given up before it is answered, as when its
  command is cancelled, and no other call is out, the server gets 2 seconds to answer a `ping`, and a connection that does not is dropped. A
  request that is in flight when the connection closes or times out is not repeated,
  because a tool call may already have taken effect: it exits 1 and says to run the
  command again. A late failure from an older generation does not drop a newer
  connection.
- **List changes.** A server of `2025-11-25` or before says unasked that a list changed. From `2026-07-28` on it
  says so only on a stream, so Servo opens one (`subscriptions/listen`) for the lists that the server says it tells of. One that
  ends is opened again after 1 second, then after twice as long each time, up to 5 minutes, and a server that refuses it is not asked again.
- **Tool list.** Fetched once per connection (every page, up to 64), and again
  when the server says that it changed. One that came with `ttlMs` is fetched again after that time, unless the server tells of changes. rmcp's own
  cache of responses is off. A read-only session fetches it
  again for each command.
- **Stop.** When the session ends, its connections close together within about
  four seconds: a stdio server's stdin is closed, its process group gets `SIGTERM`
  after 3 seconds, and what is still running is killed when the connection drops.
- **Reload.** `/reload` registers the plugin again, which builds fresh connections
  and stops the old ones; each server starts again the first time a command needs it.
  When the session takes in a changed config by itself, after `/mcp` or any other command that writes one
  ([`apply_config`](plugin-system.md#session-api)), a server whose
  definition is the same goes on running under the new registration, with what it holds.
  The one that changed or is gone is stopped, and so is a project's server that was started in a
  [sandbox](#containment) other than the one that commands have now. Nothing is replaced or stopped before the
  session goes by the new registration, so one that fails leaves every server as it was. This works because the host registers the
  same plugin instance again, says what for, and calls it once the registration is used
  ([plugin system](plugin-system.md#lifecycle)); nothing is process-global.

## Prompts and resources

A server lists both once a connection is up, and again when it says that a list changed. Servo asks only for
the kinds that the server says it has, and keeps at most 2,000 of each and 2,000 characters of each description.

**Kept between sessions.** What a server listed is written to `~/.servo/cache/mcp/<name>-<digest>.json`
(directory `0700`, file `0600`), where the digest is of the server's whole definition, so that prompts and
resources can be offered before the server has started. It holds names, titles, descriptions, addresses, and
arguments, and never what a prompt or a resource holds. The names of its tools, and whether each is tagged read-only and not
destructive, are in `<name>-<digest>.tools.json` beside it, for a plugin that asks which servers can change something
(`HostContext::service::<dyn McpSources>`, as [reflection](reflection.md#something-wrong-outside-the-project) does) without connecting.

**Prompts.** The prompts of an approved server are the slash commands `/<server>:<prompt>`, through a
[slash command source](plugin-system.md). A character of a prompt's name that a command cannot have is typed `_`.

- Its arguments follow in the server's order. Quotes hold words together, and the last argument takes the rest
  of the line. When a required one is missing, the line goes back into the field and a warning says what it is.
- The server's messages become one message of the person's, sent at once and shown whole in the transcript. An
  exchange with both sides is written with `User:` and `Assistant:` before each part. A message over 256 KiB is refused.
- A resource that a prompt holds is a `<resource>` block in the message. Data that is not text is named there
  with its type and size and not sent. Text is escaped like other [server text](#the-mcp-server-command), and a closing
  tag in it cannot end the block.
- Text the server wrote does not count as the person's own words for [auto mode](auto-permissions.md).

**Resources.** They are for the model alone, and `@` in a message names none of them.
`mcp-<server> --resources` lists them, with `--grep` and `--all` as for tools, and
`mcp-<server> --read <address>` prints one. The tool listing says how many there are, since nothing else tells
the model. Both only read, so a read-only session has them and no permission question is asked for them.

## OAuth

Remote servers (`http`, `sse`) that answer `401` need a login, whether or not the answer has a challenge. Servo implements
the MCP authorization flow through rmcp's `AuthorizationManager`. OAuth discovery,
metadata, registration, and token requests go through Servo's workspace `reqwest`
client (rustls with compiled-in roots and ring, never the system certificate
store): requests default to a 30-second timeout and responses over 1 MiB fail.
rmcp's own reqwest 0.13 is built without TLS features and is not called.

1. **Discovery:** an unauthenticated GET of the server URL for its `WWW-Authenticate`
   challenge, then protected-resource metadata (from the challenge or the well-known
   URL), then authorization-server metadata or OpenID configuration. A server that
   answers the GET with neither a challenge nor well-known documents cannot be logged
   in to.
2. **Client identity:** the configured `oauth.client_id` (with `oauth.client_secret`
   read from the secret store when set), else dynamic client registration. Client ID
   metadata documents are not used, because Servo hosts no document to point at. A
   dynamically registered client is saved under `mcp/<server>/client` before the
   browser opens, so a denied or interrupted login leaves it for the next attempt.
   It is reused only when the server URL, resolved issuer, and exact redirect URI
   all still match; if its saved loopback port cannot bind, the login uses an
   ephemeral port and registers again. rmcp has no RFC 7592 client update or delete,
   so a replaced or abandoned dynamic registration remains at the authorization
   server and Servo cannot revoke it.
3. **Authorization:** PKCE (`S256`) with the `resource` parameter. After resolving
   metadata, Servo listens on `127.0.0.1` at `/callback`: on `oauth.callback_port`
   when configured (a bind failure is a config error), else on a saved
   registration's redirect port when free, else on an ephemeral port. The listener
   serves at most 32 connections at once and refuses excess connections with a
   fixed 503 page. Each connection gets 10 seconds to send a request head of at
   most 8 KiB; an oversized request gets 400, another path gets 404, and a
   wrong/missing `state` or malformed callback gets 400 while the wait continues.
   Responses are fixed HTML and never echo request data. Servo opens the system
   browser (`open` on macOS, `xdg-open` elsewhere) and always announces the URL
   with server text and URL control characters escaped; it waits up to five
   minutes. A provider `error` with the right `state` ends the login; a granted
   code is exchanged only when `state` and any supplied callback `iss` match the
   expected state and resolved issuer, so an issuer mismatch neither exchanges the
   code nor stores credentials.
4. **Storage:** the credentials (client id, tokens, scopes, issuer, and the server
   URL they belong to) are one JSON value in the secret store under
   `mcp/<server>`. A credential whose URL no longer matches the server's `url`, or
   whose client id differs from a pinned `oauth.client_id`, is ignored, so a
   re-pointed server asks for a new login. A configured client secret is read from
   its own secret each time and is never written into `mcp/<server>`; a dynamically
   registered client's secret, if any, stays in `mcp/<server>/client`, which is
   never printed or debug-formatted.
5. **Use:** a connection loads the credential and sends the access token,
   refreshing it within 30 seconds of expiry and once on a `401`; a refreshed
   token is written back. Refreshes are serialized across processes by a file lock
   under `SERVO_HOME/locks/mcp`, so two Servo processes cannot rotate the same
   refresh token against each other. One that waits for that lock longer than 10
   seconds fails with an error that names it. A refresh the server rejects leaves the
   server in `needs login`.

`servo mcp login <name>` and `/mcp login <name>` run the flow. `servo mcp rm`
deletes both `mcp/<name>` and `mcp/<name>/client` when no remaining file defines
the name, attempting both deletions even if one fails and reporting any failure.

## Surfaces

`servo mcp` and `/mcp` are one delivery ([surfaces](surfaces.md#command-structure)).

```text
servo mcp [ls] [--json]
servo mcp tools <name> [--json]
servo mcp add <name> [--scope user|project] [--description TEXT]
              [--env KEY=VALUE]... [--env-secret KEY=SECRET] ... -- <command> [args...]
servo mcp add <name> --type http|sse --url URL [--insecure]
              [--scope user|project] [--description TEXT]
              [--header NAME=VALUE]... [--header-secret NAME=SECRET]...
              [--oauth-client-id ID] [--oauth-client-secret SECRET]
              [--oauth-scope SCOPE]... [--oauth-callback-port PORT]
servo mcp add-json [<name>] <json|-> [--scope user|project]
servo mcp rm <name> [--scope user|project]
servo mcp login <name>
servo mcp logout <name>
servo mcp approve <name>
```

- **`ls`** (default; alias `list`) connects to every effective server in parallel
  with a 10-second limit and prints `NAME`, `TYPE`, `SCOPE`, `STATUS`, `TOOLS`,
  and `SOURCE`. Status is `ready`, `failed: <reason>`, `needs login`, or
  `shadowed by <file>`, `needs approval`. A project that is not trusted
  contributes no rows, and a line on stderr names it with the `servo trust grant`
  hint. An unapproved project server is a `needs approval` row and is not probed
  or started. `--json` prints an array of
  `{name, type, scope, source, status, error?, tools?, shadowed_by?}` with
  `status` one of `ready`, `failed`, `needs_login`, `needs_approval`, `shadowed`.
- **`tools <name>`** lists the server's tools as `mcp-<name>` does; `--json`
  prints `[{name, title?, description?, input_schema}]`. Both forms apply the
  server-text rendering above.
- **`add`** writes `mcp.servers.<name>` with a JSONC-preserving edit. `--type`
  defaults to `stdio`, or `http` when `--url` is given. `--insecure` is a
  boolean opt-in that allows a plain `http` URL; absent it, remote URLs must use
  `https`. `--env-secret`,
  `--header-secret`, and `--oauth-client-secret` name a stored secret; no flag
  takes a secret value. `--scope` defaults to `user`. `--scope project` writes the
  trusted project root's `.servo.json`, creating it if absent, and is refused in
  an untrusted project with the `servo trust grant` hint; it never writes
  `.mcp.json`. A name already defined at that scope, in any `.servo.json`, is
  refused with a hint to `rm` it first. One that only `.mcp.json` defines is written
  as an override, and the output says which file it overrides. The
  entry is validated before anything is written.
- **`add-json`** takes one server's object, or an `mcpServers` object that holds one, and writes what
  `add` would, with the same validation and refusals. A name given before the JSON wins over the one in
  `mcpServers`. A `url` with no `type` is `http`. In project scope, `add` and `add-json` refuse a `${NAME}`, since a `.servo.json` does not fill it. It reads the JSON from standard input with `-`, and refuses a key
  beside `mcpServers`, more than one server, and a field that no server takes, each by name. `/mcp` has no form of it.
- **`rm`** (aliases `remove`, `delete`) removes the entry from the given scope
  (default `user`); in project scope, from the nearest `.servo.json` that defines
  it. A name the scope does not define is refused, naming where it is defined,
  and one that only `.mcp.json` defines is refused naming that file, since Servo
  never writes it, with a hint to override it with `add --scope project`.
- **`enable <name>`** and **`disable <name>`** turn one server off and on. `disable` writes
  `mcp.servers.<name>.disabled = true` in the given scope (default `user`), and `enable` removes the key. A name that scope
  does not define exits `2`, naming the file that does; one that only `.mcp.json`
  defines exits `2` naming that file, which neither command writes, with a hint to override it with `add --scope project`. A disabled server registers no command, is not started, probed, or logged in,
  and still shadows a farther definition of its name. Its login is kept, and so is its approval, since the key is not part of the
  definition that is approved. `ls` shows it as `disabled`, and `tools` on it exits `1`. It applies to the next session or after `/reload`.
  In project scope the edit changes the project's content, as `add` and `rm` do, so the project has to be trusted again before
  anything of it counts, the next `enable` included. The output says so and names `servo trust grant`. When a nearer
  file's definition of the name is the one in effect, the output says which file that is. `disabled` is a boolean that every kind of
  server takes, and an older Servo refuses it as an unknown key. `/mcp` has no form of the two.
- **`login`** runs the OAuth flow for an `http` or `sse` server; it is refused for
  a stdio server.
- **`logout`** deletes the stored login and keeps the entry. It applies to a server that is off or not approved,
  says when there was no login (exit `0`), and never asks the secret store about a stdio server. A connection reads the
  login for each request, so a running session loses it without `/reload`. The grant at the service
  stays, and the output says so.
- **`approve <name>`** records an exact-definition approval for one project
  server in the trust store, as approving it in [`/mcp`](#the-page) does. It prints the definition that it
  approved, and the page shows all of one before the approval: every field, plain header values, and
  the variables that are filled from the environment. It refuses an untrusted project (with the
  `servo trust grant` hint), an unknown name, and a user-scope server (always
  approved), naming the problem. Success says the server starts with the next
  session or after `/reload`.
- Errors use the standard `error:`/`hint:` pair. A usage, validation, or config
  error exits 2. A server that fails during `ls` is reported in its row, not as an
  exit status; `tools <name>` and `login <name>` have no row, so a server failure
  there exits 1.

`/mcp [ls|tools <name>|add …|rm <name>|login <name>|logout <name>]` takes the same arguments, and
bare `/mcp` opens [the page](#the-page). `/mcp ls` prints the table, starts any server that has not
started, and shows an unapproved project server as `needs approval`; `tools` and `login` on such a server
fail with a hint to open `/mcp`. There is no `/mcp approve`: a person approves a server after seeing what it
runs, on the page.

`/mcp add` and `/mcp rm` apply to the session at once, or once the running turn ends, and say which
([applying config](plugin-system.md#session-api)). The other servers go on running. A session that cannot take
the change says why, and the entry stays written.

### The page

Bare `/mcp` opens a page over the whole surface ([acting on a page](plugin-system.md#a-page-that-can-be-acted-on)).
A surface without pages prints the table of `/mcp ls` instead.

- **Servers** stand in three groups: what needs the person (approval, a login, a server that did not start), ready, and
  off. The side shows the chosen one's state, what went wrong with the last lines it wrote, its program or address, what it sets, and
  where it is defined. Values of variables whose names look like secrets and all plain header values
  are not shown. Opening the page starts the approved servers. One that stops while the page is up is started again
  once, and is then shown as one that did not start.
- **Inside a server** are its tools, prompts, and resources. The description and arguments of each are beside it. `/` searches
  over all servers and everything they offer, from what is known without asking them. A prompt is put
  into the field, as `/server:prompt `, for the person to go on with. A resource shows its address, and `v` shows what it holds.
- **Actions**, also under `Ctrl+K`: approve, log in, log out, try again or restart, turn off or on, add, and remove. `Enter` does
  what the row needs most. Removing asks first. Restarting stops one server and starts it again.
- **Approving** shows every field of the definition, as the digest covers it, before it records the approval for that
  definition. It is the one approval outside a terminal command, and no model-run command reaches it.
- **Logging in** opens the browser and shows its address, and waits behind a question that offers to stop waiting. Stopping stores
  nothing.
- **Adding** asks for one thing at a time: a program, an address, or the JSON of its docs, then a name, which Servo suggests,
  and where it is saved. A program's key is asked for by its variable and then its value, goes into the secret store as `mcp-<name>`, and only
  its reference is written to config. The server is started before the page says that it works.

**A project's file.** A change made in `/mcp` to a project's server renews the project's trust for exactly that
change, and only if the project was trusted as it stood just before (`SettingEdit::keep_trust`). A server added to a
project there counts as approved, since the person who typed it saw it. Any other change to the file has to be
trusted again, as [always](#scopes-and-precedence), `servo mcp` in a terminal included.

**Agent access.** Under `SERVO_BASH`, `servo mcp add`, `add-json`, `rm`, `login`, `logout`,
`approve`, `enable`, and `disable` (and their help) are refused with exit 2 and omitted from help: adding
a server can be host code execution outside the sandbox, approving one is the owner's to do, and login is
interactive. `servo mcp ls` and `tools` stay available.

## Containment

**A project's stdio server runs as the model's commands do** ([ADR-0153](../adr/0153-a-projects-programs-run-as-commands-do.md)):

- Servo starts it with the session's executor, so it can write, read, and reach what a command of that session can. A read-only session holds it too.
- Its environment is that of commands, without `SERVO_*`, and with what `env` in its definition adds. A variable that commands do not get has to be named there.
- `servo mcp ls`, `servo mcp tools`, and the checks of an app start it in the same sandbox, with a temporary folder that is deleted afterwards.
- With no executor to run it in, it does not start.
- When it fails to start in a sandbox, the error says so and names the setting below.

The owner can let one out, in the user config only: `mcp.outside_sandbox` is an object of lists of server names by project folder, such as
`{ "~/work/api": ["db"] }`. A linked worktree counts as its main checkout. The definition still needs its approval.

**Every other server runs outside the executor** ([ADR-0025](../adr/0025-mcp-client.md)): a
stdio server of the owner's can do anything its user can, and remote traffic leaves from the
host rather than through the egress broker, so `sandbox.network` does not
apply to it. Such a stdio server also inherits Servo's environment, as any program a
person starts from a shell does. A server of an [Agent Plugin](agent-plugins.md#environment-and-secrets) gets a cleared one. The boundary is configuration:

- Read-only is decided by the tags a server puts on its own tools, so it stops an honest
  server's write tools and does not contain a dishonest one. It does not limit what a
  server does as it starts.
- User config is the user's own, and its stdio servers start in the neutral
  Servo home directory rather than an opened project; `cwd`, relative commands,
  and anchors resolve against the defining config file, not the caller's
  directory. A user can still opt a server into a project directory explicitly.
- Project config needs a trust grant plus an exact-definition approval for each
  server before its program starts; an approval covers only the approved
  definition and any effective change invalidates it. Secret references cannot
  name the reserved `mcp/` login namespace, nor the owner's logins under `provider/` and `github/`. The MCP `roots` response tells a
  server the project root but gives it no additional filesystem access.
- Remote URLs are `https` unless the person sets `insecure: true` (or
  `--insecure`), which allows cleartext `http` even on loopback.
- The `macos` executor write-protects every `.servo.json` under the working
  directory and from the project root down to it, and the project root's
  `.mcp.json` and `.cursor/mcp.json`, so a sandboxed command cannot ordinarily plant a server in a
  trusted project and have it run after the next reload. The
  protection has a known limit: Seatbelt checks the path being created, so a
  command that builds a directory tree outside the workspace and renames it in
  can place a `.servo.json` or `.mcp.json` inside it. The `.git` protections
  share the limit. Treat the write protection as defense in depth, not as the
  boundary.

## Views of a server

A tool can come with a page ([MCP Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)). While an app
that can show it is there, the client says so in its handshake (`extensions`, `io.modelcontextprotocol/ui`), and a call of such a tool hands the page to the
app. A server that was started without an app is asked for its tools as it is. How views are shown, what they can ask, and how a call from one is decided
is in [canvases](canvases.md#views-of-mcp-servers).

## SDK seams

The plugin uses these additive `servo-agent-plugin-sdk` contributions, documented in
the [plugin system](plugin-system.md):

- `Command::help`, for help computed when asked.
- `Command::preview`, for what the owner reads before a call in [a session with one command](permissions.md#a-session-with-one-command):
  the tool, every argument, and the lines that differ from the item as the session read it last, when that answer was JSON with a field of the same name.
- `PluginConfig::extension::<Vec<SettingsLayer>>()` (with `ConfigScope`), each
  file's own settings with its scope and path.
- `HostContext::secrets()` (a `SecretsHandle`), the build's secret store, readable
  once registration is over.
- `PluginAdmin::edit_plugin_setting` (with `SettingEdit`), so `/mcp add` and
  `/mcp rm` write config through the host's JSONC writer, which core also exposes as
  `servo_agent_core::edit_plugin_setting` for the CLI.
- `Registry::slash_command_source` for the prompts.
- `FrontendServices::open_page`, `fill_prompt`, and `PluginAdmin::approve_entry`, for the page.

## Testing

- Unit tests cover config parsing and precedence, argument conversion, output
  rendering, bounded stdio stderr, the PID registry, the legacy SSE transport,
  the OAuth credential store, registration reuse, and the callback listener.
- Integration tests in the plugin drive real connections against fixture servers:
  a stdio server binary and in-process Streamable HTTP, legacy SSE, and OAuth
  authorization servers on loopback. They cover protocol result variants, a
  hundred-tool listing and refresh, concurrent in-flight failure without replay
  followed by reconnect, and callback issuer mismatch.
- End-to-end tests run the real `servo` binary: a scripted model calls
  `mcp-<server>` against the stdio fixture, `servo mcp add`, `ls`, `tools`, and
  `rm` round-trip config, and a project root `.mcp.json` contributes servers only
  when the project is trusted and each server is approved, with Servo config
  overriding it. One such file has a field, a transport, and a name that Servo does
  not take, a variable with and without a value, and a server that works. An untrusted
  project with only a `.mcp.json` gets the question in a terminal and the warning in
  `servo run`.
