---
type: Technical Spec
title: Extension design notes
description: "How planned capabilities map onto the existing seams: commands, hooks, executors, providers, and the session API."
tags: [spec, tech, plugins]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# Extension design notes

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0002](../adr/0002-compile-time-plugins-then-jsonrpc.md)

The test of the seams is that a planned capability lands as a contribution rather than as a change to the loop. Each row below names the mechanism and the plugin that would carry it.

## Extension Design Notes

| Item | Design |
|---|---|
| macOS sandbox | Base executor plugin `sandbox`, `macos` executor (`F35`, [executors](executors.md#macos-containment)). The profile is generated from policy config, and `sandbox.network = allowlist` routes through a loopback egress broker. Denial metadata is audited. The executor detects refusals and honors per-spawn grants, and the core tool path asks and reruns (`F36`, [executors](executors.md#escalation-on-denial)). |
| Context files | `context_files` plugin (`F48`). Prompt contribution: each configured root file (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `CONTEXT.md`, `.github/copilot-instructions.md` by default) verbatim, each capped at `max_context_read_tokens` (3500) and `max_context_read_lines` (200) and cut on a line boundary, with a footer naming the lines shown (bytes, when a single line is longer than the byte cap), plus, while `read_nested` is on, one line noting that nested context files are auto-attached to a bash command's output. With `read_nested`, a `ToolAfter` hook attaches nested files, and glob-matched rule files, to the result of a command that touches their directories; a `ToolBefore` hook reads the command's paths shell-style, and a `ModelRequest` hook rebuilds what was already attached from the annotations on the tool results the model is actually sent (after the context policy), never from their text, so resume needs no state of its own and a dropped output lets its file attach again. A result recorded before annotations existed carries none, so its files attach once more. Always rules go in the prompt; described and manual rules are indexed for the model to read on demand. |
| Skills | `skills` plugin (`F49`, [ADR-0024](../adr/0024-publish-the-skills-plugin.md)). Skills are `SKILL.md` directories per the [Agent Skills specification](https://agentskills.io/specification), found in `skills.global_dirs` and, for a trusted project, `skills.project_dirs`. A `skills.index` prompt block lists each by name and description. `skill <name>` prints the body (first 200 lines), `Full skill path:`, and `Other skill files:`; `servo skill ls` reports what was found, shadowed, and skipped. Each skill is also a slash command `/<name> [args]` that sends the same text as the turn inside a `<skill name="<name>">` block, with any `<skill` or `</skill` in its body escaped in any letter case, and yields to other plugins' names. Optional `argument-hint`, `disable-model-invocation`, and `user-invocable` frontmatter set the usage `/help` shows, hide the skill from the model (prompt block, `skill <name>`, and `servo skill ls`), and drop its slash command. `servo skill [ls\|load <name>]` runs the same command for a person. |
| MCP | `mcp` plugin ([MCP client](mcp.md)). Each configured server becomes the command `mcp-<server>`, over stdio, Streamable HTTP, or legacy SSE, with OAuth for remote servers. `--help` lists tools. `mcp-<server> <tool> --json '<args>'`, or flags generated from top-level scalar properties of the tool's JSON Schema. Servers run on the host, outside the sandbox. |
| Agent Plugins | Planned (`F183`, [Agent Plugins](agent-plugins.md)): plugins in the format of the Agent Plugins specification and in Claude Code's, with their skills, MCP servers, hooks, agents, and commands. |
| External harness plugins | [Deferred](../ROADMAP.md#deferred). Subprocess speaking JSON-RPC over stdio ([protocols.md](protocols.md#external-plugin-protocol)). SDKs for Rust, then Python (`@tool` decorator), then TypeScript. |
| Context management | `context` command: `usage`, `drop <ids>`, `summarize <ids> --text`, `pin <ids>`. Edits are `context.edit` events applied by the default `ContextPolicy`. A meter hook appends `[context <percent>%]` to a tool result when the window first reaches each 10% step from 50% up, as a warning from 90%. |
| Hooks for users | `hooks` plugin (`F51`, [ADR-0040](../adr/0040-user-hooks-and-mcp-elicitation.md)): `hooks.handlers` entries of type `command` (absolute path, direct exec, JSON stdin, exit 2 blocks) or `http` (POST redacted JSON, configured headers only) across 18 configurable events over 21 non-exhaustive points. Decisions include `block`, permission `allow`/`deny`/`ask`/`defer`, and `hook.completed` reports every invocation. `notification` is removed and `file_changed` deferred. See [plugin system](plugin-system.md#hooks). |
| Undo/checkpoints | `checkpoints` plugin (`F52`, [ADR-0034](../adr/0034-checkpoints-plugin.md)). A shadow git repository in the session's plugin state directory (`<session>/plugins/checkpoints/`), written by `ToolBefore` and `ToolAfter` hooks: one restore point per call that changed the checkout, plus one for changes made between calls and one for each undo. It runs only inside a git checkout and never touches the checkout's refs, index, or config. `/undo` lists the restore points, restores a chosen one's before-state, names what it changed, and tells the model in the next user message. `checkpoints.max_history` (default 50) bounds the rows. See [plugin system](plugin-system.md#checkpoints-plugin). |
| Providers | Servo's own APIs are built into core ([provider APIs](provider-apis.md)). A plugin adds another through `Registry::provider` |
| Subagents, `/btw`, spend limits, cost, keychain | As in the Session API table. Spend limits are the `budgeting` plugin (`F12`); cost uses the model's `pricing`, else the models.dev catalog's price (`F118`), with its cache rates. Keychain through the `keyring` crate. |
| Desktop | A native [Mac app](mac-app.md) first, and later the page of the [web interface](web.md) in a window [on Linux](linux-app.md) and Windows. Each reaches every session through one [`servo rpc`](rpc.md) process ([ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)). |
| Canvases | Planned `canvas` plugin: pages that the model makes and panels from MCP servers and plugins, through `Registry::canvas` and `canvas.*` calls on the session connection ([canvases](canvases.md)). The Chromium that the model drives is a part of the Mac app and no plugin ([browser canvas](browser.md)). |
| Inspector | Desktop view over events and request recipes, using the session connection's inspection operations |
| Linux sandbox, Docker | Executor plugins. Docker keeps the loop on the host and runs `docker exec` with the socket bind-mounted. |
| Web interface | A plugin that serves a page on loopback and carries the messages of [`servo rpc`](rpc.md) to it ([web interface](web.md)) |
| ACP | `servo acp`, which translates between an editor and the messages of [`servo rpc`](rpc.md) ([editors](editors.md)) |
