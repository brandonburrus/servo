---
type: Architecture Decision Record
title: "ADR-0126: A shared user config file at ~/.agents/servo.json"
description: Read ~/.agents/servo.json as the lowest config layer, below the Servo home's config.json, so config can be shared across tools.
tags: [spec, adr, config]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-28T00:00:00Z" }
---

# ADR-0126: A shared user config file at `~/.agents/servo.json`

**Status**: Accepted
**Date**: 2026-12-28
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md)

## Context

Servo already looks for user and project skills and agent definitions in
`.agents` directories shared with other coding tools. Its configuration is
layered from the user file (`~/.servo/config.json`, moved by `SERVO_CONFIG` and
`SERVO_HOME`), then project `.servo.json` files, then the environment, `-c`,
and CLI flags. The owner wants a user config file under `~/.agents` too, read
below the Servo home's config.

## Decision

Read `~/.agents/servo.json` when it exists as the lowest config layer. The
priority order, highest first, is: CLI flags, `-c`, environment, project
`.servo.json` files (nearest to the cwd wins), the Servo home's config file
(`SERVO_CONFIG`, otherwise `$SERVO_HOME/config.json`, otherwise
`~/.servo/config.json`), then `~/.agents/servo.json`.

- `~/.agents/servo.json` is resolved from the user's home directory (`HOME`) and
  is not moved by `SERVO_HOME` or `SERVO_CONFIG`. With no home directory it is
  skipped.
- It is JSONC and is checked as a user layer: it may set user-only keys and is
  narrowed as a user, not a project, layer. It merges key by key under the same
  rules as any other layer, and an error or provenance names the file.
- Servo never writes it. Config writers still target only the Servo home's config
  file, and `servo config ls` still lists only that file; `--resolved` shows this
  layer with its source.
- It is protected as the Servo home's config file is: the `macos` executor denies
  reading and writing it, whether or not it exists, no grant opens it, and it cannot
  be attached. It may define MCP servers that run outside the sandbox with no
  approval, so a sandboxed command that could write it could leave the sandbox.

## Alternatives Considered

### Keep only the Servo home's config file

- **Pros:** One user file to edit and write.
- **Cons:** Nothing in `~/.agents` can carry the one Servo configuration shared
  with a setup that keeps its files there.
- **Why rejected:** The owner asked for a shared user config in the order above.

### Put a project config in `.servo/config.json` or `.agents/servo.json`

- **Pros:** Matches the project-level `.servo/agents` and `.agents/agents`
  directories.
- **Cons:** Project configuration already has `.servo.json`, whose trust, sandbox
  protection, and writes are settled; another project file would duplicate that.
- **Why rejected:** The owner chose the user-level chain instead.

### Put `~/.agents/servo.json` above the Servo home's config

- **Pros:** A shared file would win in a Servo home setup.
- **Cons:** `~/.servo` is Servo's own home and should have the last word over a
  shared location.
- **Why rejected:** The owner put `~/.servo/config.json` above it.

## Consequences

- A user can keep configuration in `~/.agents/servo.json`, and a key there is
  overridden by `~/.servo/config.json`, `-c`, environment, and flags as above.
- Errors and `servo config ls --resolved` can name a file Servo never writes.
