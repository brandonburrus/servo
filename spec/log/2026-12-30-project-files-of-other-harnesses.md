---
type: Log Entry
---

- Servo reads the [project files of other harnesses](../tech/other-harnesses.md#project-files) (`F220`): `.claude/CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.override.md`, `.claude/rules`, files that a context file imports with `@path`, `.cursor/agents`, `.cursor/mcp.json`, `.claude/commands`, and `.worktreeinclude`.
- The owner decided that commands and `.worktreeinclude` need a trusted project once, and that later changes to them don't ask again ([ADR-0171](../adr/0171-trust-opens-files-it-does-not-cover.md)).
- `context_files.claude_rules` is experimental until the release that ships it.
