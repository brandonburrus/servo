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

- **Shape.** A JSON object whose `mcpServers` map names servers. Each entry is a
  server definition with the same fields and validation as an `mcp.servers`
  entry (`type`, `command`, `args`, `env`, `cwd`, `url`, `insecure`, `headers`,
  `oauth`, `description`, `start`, `timeout_s`); `type` defaults to `stdio`, and
  a `url` with no `type` is `http`. Plain strings in `env` and `headers` and
  Servo secret references both work. Claude's `${VAR}` interpolation is not
  performed. Relative `command` and `cwd` values anchor to the project root. An
  unknown key, malformed file, or invalid entry is a config error naming
  `.mcp.json` and the key path.
- **Precedence.** `.mcp.json` is the lowest source: every Servo config file
  overrides it, whether the nearest project `.servo.json`, a farther one, user
  config, or `-c`. A losing `.mcp.json` definition is reported as shadowed with
  the file that won, as other losing definitions are.
- **Trust and approval.** The file is project scope: it contributes no servers
  while the project is untrusted, and `servo trust grant` is required. Each
  server also needs the existing exact-definition approval; a changed
  `.mcp.json` definition invalidates its approval and an added one needs a new
  approval. Project trust's content digest does not include `.mcp.json`; the
  per-server approval already gates what can run.
- **Writes.** Servo never writes `.mcp.json`. `add --scope project`, `rm`,
  `enable`, and `disable` still change only `.servo.json`. A name defined in
  `.mcp.json` counts as defined at project scope for refusing `add`; an
  operation that would have to change a definition supplied only by `.mcp.json`
  is refused and names that file. The `macos` executor write-protects the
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

### Expand `${VAR}` in `.mcp.json` like Claude Code

- **Pros:** Files relying on interpolation would load unchanged.
- **Cons:** Expanding the process environment into arguments and headers puts
  secrets on command lines and makes the approved definition depend on ambient
  state, which Servo's secret references avoid.
- **Why rejected:** Servo secret references stay the one way secrets reach a
  server. Files using `${VAR}` keep it literally, or move to `.servo.json`.

## Consequences

- A trusted project with a `.mcp.json` lists its servers in `servo mcp ls` and
  `/mcp ls` with `.mcp.json` as their source, each needing an approval before it
  starts.
- A server name in `.mcp.json` can be overridden by any Servo config layer with
  no edit to `.mcp.json`.
