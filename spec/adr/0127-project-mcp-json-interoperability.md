---
type: Architecture Decision Record
title: "ADR-0127: Read a project root .mcp.json for MCP interoperability"
description: Read Claude Code's .mcp.json at the project root as the lowest MCP server source, below Servo config, under project trust and per-server approval.
tags: [spec, adr, mcp]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0127: Read a project root `.mcp.json` for MCP interoperability

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0025](0025-mcp-client.md)

## Context

MCP servers are configured only through the `mcp.servers` map in Servo's config
layers. A project written for Claude Code keeps its servers in `.mcp.json` at
the repository root, so moving between the two tools means duplicating them.
ADR-0025 already sets the trust boundary: servers run on the host, project
definitions need a trust grant and a per-server approval of the exact
definition, and Servo writes only `.servo.json`. Agent Plugins packages already
have their own `mcp.json`, which stays as [Agent Plugins](../tech/agent-plugins.md)
specifies and is not this file.

## Decision

Read the project root's `.mcp.json` as an MCP server source, only for
interoperability with Claude Code. The project root is the git repository root,
or the workspace alone outside a repository.

- **Shape.** A JSON object whose `mcpServers` map names servers, in Claude Code's
  format. `type` is `stdio`, `http`, its alias `streamable-http`, or `sse`. It
  defaults to `stdio`, and a `url` with no `type` is `http`. `timeout`, in
  milliseconds, is read as `timeout_s`, rounded up, and `oauth.clientId` and
  `oauth.callbackPort` as Servo's own two. The fields of an `mcp.servers` entry are
  read too. Relative `command` and `cwd` values anchor to the project root.
- **What Servo cannot use never stops a start.** A field it does not read, such as
  `alwaysLoad`, is ignored with a notice. A server it cannot run is skipped with a
  warning that names it and says why, such as one with `headersHelper` or `ws`, or
  one with a wrong value. A malformed file gives a warning and no servers. The
  others load. Agent Plugins read this format the same way.
- **Names.** Capitals, dots, and underscores become lower case and hyphens, as for
  the servers of Agent Plugins. That name is the one that Servo config overrides and
  that is approved. Of two that then meet, the first in the file stays and the other
  is skipped with a warning.
- **Variables.** `${NAME}` and `${NAME:-default}` in `command`, `args`, `env`, `url`,
  and `headers` are filled from the environment, else from the default, when the
  server starts. `CLAUDE_PROJECT_DIR` is the project root. A server with one that has
  no value does not start, and says which. The approval shows the definition
  unfilled, names each variable it reads, and covers exactly that text, so a new
  variable or another address needs a new approval. A filled value is never written,
  shown, or logged.
- **Precedence.** `.mcp.json` is the lowest source: every Servo config file
  overrides it, whether the nearest project `.servo.json`, a farther one, user
  config, or `-c`. A losing `.mcp.json` definition is reported as shadowed with
  the file that won, as other losing definitions are.
- **Trust and approval.** The file is project scope: it contributes no servers
  while the project is untrusted, and `servo trust grant` is required. A project
  root with a `.mcp.json` counts as one with project config, so the trust question
  is asked for it outside a repository too. A headless run in an untrusted project
  goes on without its servers, and a warning names the file and `servo trust grant`.
  Each server also needs the existing exact-definition approval; a changed
  `.mcp.json` definition invalidates its approval and an added one needs a new
  approval. Project trust's content digest does not include `.mcp.json`; the
  per-server approval already gates what can run.
- **Writes.** Servo never writes `.mcp.json`. `add --scope project`, `rm`,
  `enable`, and `disable` still change only `.servo.json`. `add --scope project`
  takes a name that only `.mcp.json` defines, writes the override, and says which
  file it overrides. `rm`, `enable`, and `disable` of such a name are refused, name
  that file, and hint at the override. The `macos` executor write-protects the
  project root's `.mcp.json` as it does `.servo.json`.

## Alternatives Considered

### No interoperability; `.mcp.json` is ignored

- **Pros:** One configuration format and one trust story to document.
- **Cons:** An MCP setup already written for Claude Code has to be copied into
  `.servo.json` and approved again by hand.
- **Why rejected:** The owner wants interoperability for projects that already
  have `.mcp.json`.

### Walk every directory from the project root like `.servo.json`

- **Pros:** A nested `.mcp.json` could override a farther one.
- **Cons:** Claude Code reads one file at the project root, and a walk would
  import files the other tool did not use.
- **Why rejected:** The owner asked for the root file only.

### Let Servo write `.mcp.json`

- **Pros:** One writer for the servers it reads.
- **Cons:** It would rewrite a file another tool owns, without the JSONC and
  provenance rules of Servo's own config.
- **Why rejected:** Servo config files remain the only files its writers touch.

### Keep `${VAR}` as literal text

- **Pros:** Servo's secret references stay the one way a secret reaches a server,
  and none lands on a command line.
- **Cons:** `${VAR}` is how a shared file names a key, so `Bearer ${API_KEY}` would
  load and then fail to sign in.
- **Why rejected:** Such files are the reason to read `.mcp.json`. The approval
  names the variables, so none is given without the owner seeing it, and a
  sandboxed command cannot read another process's arguments
  ([ADR-0078](0078-a-command-reads-only-its-own-processes.md)).

### Refuse the file at the first field or server Servo does not know

- **Pros:** A typing mistake is found at once, as in Servo's own config.
- **Cons:** The file is another tool's, and gets fields that Servo has not heard of.
- **Why rejected:** One server that Servo cannot run would take the others with it.

## Consequences

- A trusted project with a `.mcp.json` lists its servers in `servo mcp ls` and
  `/mcp ls` with `.mcp.json` as their source, each needing an approval before it
  starts.
- A server name in `.mcp.json` can be overridden by any Servo config layer with
  no edit to `.mcp.json`.
