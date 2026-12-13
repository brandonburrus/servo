---
type: Architecture Decision Record
title: "ADR-0001: Single bash tool with progressive command disclosure"
description: Single bash tool with progressive command disclosure.
tags: [spec, adr]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:26:31Z" }
---

# ADR-0001: Single bash tool with progressive command disclosure

**Status**: Proposed
**Date**: 2026-12-08
**Deciders**: @brandonburrus

## Context

Mainstream harnesses (Claude Code, the Copilot app) expose dozens of native tools and long tool-use instructions. Each new capability then costs prompt tokens on every request and needs a new tool definition. FreeHand's benchmarks show that with frontier models, a single bash tool and a ~200-word prompt matched or beat first-party harnesses on score and cost. Servo has to grow to Claude Code-level features (MCP, skills, subagents) through plugins without growing the model-facing surface.

## Decision

The model gets exactly one tool, `bash` (`command`, `description`, `timeout`, `dir`, `session`). Every other capability is a command on the bash `PATH`. Each command is listed as one index line in the system prompt and documented on demand through `<name> --help`.

## Alternatives Considered

### Native tool per capability (Claude Code style)
- **Pros**: Providers validate arguments against JSON Schema. Models are heavily trained on structured tool calls. Results are easy to render in a UI.
- **Cons**: Prompt cost grows with every plugin, and 50+ MCP tools can cost thousands of tokens. Each plugin needs provider-specific schema handling.
- **Why rejected**: It contradicts the core premise, a minimal model-facing surface, and FreeHand's evidence that the extra surface does not buy accuracy with frontier models.

### Tool search / deferred tool loading
- **Pros**: Keeps structured calls while trimming the prompt.
- **Cons**: Adds a meta-tool and a second round trip per new tool. Provider support varies.
- **Why rejected**: Bash plus `--help` already gives deferred loading, with no meta-tool and with composition (pipes, loops, `jq`) for free.

### Single bash tool + command index (chosen)
- **Pros**: Constant tool schema. Capabilities compose in shell pipelines. Plugins only add one index line. Humans can run the same commands to debug.
- **Cons**: Arguments are parsed from text, not validated by the provider. Each new command costs the model one `--help` call. Shell quoting errors become a failure class. Structured results must be printed as text or JSON.

## Consequences

- **Easier**: MCP, skills, subagents, jobs, and context management all become commands with no loop or schema changes. Sessions are provider-agnostic.
- **Harder**: Rich UI rendering of command results needs events (`command.invoked`), not tool schemas. The model cannot run interactive programs (no PTY).
- **Follow-ups**: the hosted-command dispatcher (Unix socket + shims); index budget enforcement; MCP adapter shape (one command per server).

## Revisit When

- The M0/M1 evals on the fixed 10-task subset fall below FreeHand's pass rate, and the run logs show the cause is command discovery or argument quoting.
- A provider's models start refusing or degrading with a single generic tool.
- The command index exceeds the 2000-token soft budget in the owner's normal configuration.

## Related

[Tech spec: Bash tool, Commands](../tech/agent-loop.md#bash-tool) · [PRD F1, F2](../product/requirements.md#agent-loop-with-a-single-bash-tool)
