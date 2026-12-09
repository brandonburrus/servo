# servo specs

servo is a personal AI coding agent harness written in Rust. The model gets a minimal surface: one bash tool, a short prompt, and on-demand command discovery. Every other feature, the terminal UI included, is a plugin. It is inspired by [microsoft/FreeHand](https://github.com/microsoft/FreeHand).

## Reading order

1. [product-spec.md](product-spec.md): what and why. Vision, success metrics, M0 features F1–F7, the milestone roadmap (M0–M3), and what is out of scope.
2. [tech-spec.md](tech-spec.md): how. Crates, the agent loop, the bash tool, commands and progressive disclosure, storage, CLI, performance targets, failure modes, testing. **Start with its "Assumptions made in autopilot" table**; those choices need review.
3. [tech/plugin-system.md](tech/plugin-system.md): plugin traits, hooks, the session API, built-in plugins.
4. [tech/protocols.md](tech/protocols.md): the dispatcher socket protocol, the event schema, `serve` (M2), external plugins (M1).
5. [adr/](adr/README.md): the seven foundational decisions, with alternatives and revisit triggers.

## Milestones at a glance

| Milestone | Theme | Headline |
|---|---|---|
| M0 | MVP | Loop + bash, compile-time plugins, TUI, headless `servo run`, resume, inspectability, jobs, evals |
| M1 | Daily driver | macOS sandbox, AGENTS.md, skills, MCP, context management, hooks, undo, more providers, external plugins, subagents, `/btw`, caps, cost |
| M2 | Desktop | Tauri app over `servo serve --stdio`, canvases and extensions, inspector, optional auto-compaction |
| M3 | Expansion | Linux sandbox, Docker executor, workflows, PR agent-merge, voice, ACP, web UI, Windows |

## M0 done when

- A real multi-file change to this repository is completed inside servo's TUI.
- A new command is added through a plugin with zero core edits.
- The TUI plugin can be disabled and `servo run` still works.
- Kill-and-resume preserves full history.
- The offline suite passes against the mock model server, and the 10-task eval baseline is recorded.
