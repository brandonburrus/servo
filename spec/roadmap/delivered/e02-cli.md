---
type: Roadmap
title: "E2 CLI: delivered"
description: "Finished features and slices of the CLI epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E2 — CLI: delivered

**Index**: [Roadmap](../../ROADMAP.md) · **Open**: [e02-cli.md](../open/e02-cli.md)

- [x] **F17 — Setup, configuration, and help** (M1) ([args](../../../cli/src/args.rs), [config](../../../core/src/config/mod.rs))
  - [x] **S42** — Load JSONC user config from `~/.servo/config.json` (`SERVO_HOME` changes the directory; `SERVO_CONFIG` changes the file), with comments and trailing commas allowed. Apply workspace `.servo.json` layers, `SERVO_MODEL`/`SERVO_BASE_URL`/`SERVO_API_KEY_ENV`, then CLI model flags. Resolve `model` roles (`default`, optional `summarizer`, optional `decision`) and `budgets.system_prompt_warn_limit` (default `4000`). Use the stored workspace on resume.
  - [x] **S43** — Refuse project overrides of provider endpoint, API, header, capability, and key-source settings; telemetry, logging, and `experimental`; `bash.env_strip`; session-behavior `tui.submit_while_running`; planned `permissions` and `session`; and every plugin/built-in top-level entry (including `<id>.disabled` and `<id>.hook_timeout_s`). TUI rendering preferences (`tui.bash_verbosity`, `tui.transcript_verbosity`, and future `tui.components`) remain project-settable. Report the file, key, and remedy. `F35` supersedes the sandbox exclusion: a project `sandbox` block is shape-checked and accepted only where it narrows the effective user policy.
  - [x] **S44** — Resolve the default, summarizer, and decision model roles and each role's endpoint before starting a task; fail early on missing configuration or credentials, naming the role and source file.
  - [x] **S45** — Show the short command index with `servo --help`, `servo -h`, or `servo help`.
  - [x] **S217** — Give topic help through `servo help <command> [subcommand...]` or that command's `--help`/`-h`; cover `run`, `session`, `session ls`, `session resume`, `session inspect`, `session inspect request`, `plugin`, and `plugin ls`.
- [x] **F18 — Headless execution** (M1) ([runner](../../../cli/src/run.rs), [entry point](../../../cli/src/main.rs))
  - [x] **S46** — Run `servo run <task|->` headlessly; `-` reads the task from stdin. Print the final answer to stdout, diagnostics to stderr, and return `0` on completion, `1` on runtime failure, `2` on usage/config error, or `3` on interruption.
  - [x] **S47** — With `servo run --json <task|->`, reserve stdout for JSON lines and leave diagnostics on stderr.
  - [x] **S48** — Use `servo run [-r|--resume[=ID]] <task|->` to continue an explicit session or the newest session a person started in the workspace; preserve the stored model unless overridden.
  - [x] **S49** — Run without invoking a TUI frontend, even when that plugin is disabled.
  - [x] **S218** — Use `servo run --no-stream <task|->` to request a complete response instead of SSE deltas.
  - [x] **S397** — Draw the reply as it arrives: each `model.delta` reaches the answer stream as text, and a round's end closes its line so a two-round turn reads as two. `--no-stream` draws the same text once, when the turn ends. The reply carries no markdown or syntax chrome in either mode (`S387` tints the block around it). `--json` records the same deltas and final reply in both modes, and a streamed reply is not drawn again when the turn's answer lands.
  - [x] **S219** — Use `servo run -q <task|->` or `servo run --quiet <task|->` to suppress progress without suppressing failures.
  - [x] **S220** — Use `servo run -m <model> <task|->` or `servo run --model <model> <task|->` to select a configured model for a new or resumed task.
- [x] **F19 — Session discovery and interactive entry points** (M1) ([sessions](../../../cli/src/sessions.rs), [manager](../../../cli/src/manager.rs))
  - [x] **S50** — `servo session [ls] [--all] [--json]` lists workspace sessions newest first with title, activity, and status. `--all` includes other workspaces and their paths; `--json` emits one complete record per line. Omitting `ls` lists by default.
  - [x] **S51** — `servo session resume [id]` opens the newest local session a person started or a unique ID/prefix in the terminal. Report ambiguity, a writer lock, or a disabled TUI rather than picking another session.
  - [x] **S52** — Skip unreadable entries with diagnostics and preserve the newest-session ordering when cached metadata is stale.
  - [x] **S221** — Bare `servo` opens a fresh interactive terminal session. If the TUI is disabled, point to `servo run` rather than silently switching to a different frontend.
- [x] **F20 — Plugin diagnostics** (M1) ([plugin listing and routing](../../../cli/src/plugins.rs), [scenarios](../../../testing/e2e/tests/scenarios.rs))
  - [x] **S53** — `servo plugin [ls] [--json]` lists installed plugins, enablement, and effective contributions with no model required. Disabled plugins remain visible with no contributions; `--json` emits one object per plugin.
- [x] **F21 — Prompt inspection** (M1) ([CLI report](../../../cli/src/inspect.rs))
  - [x] **S55** — `servo session inspect --system-prompt [--json]` renders the prompt, command index, and tool schema without a configured model.
  - [x] **S56** — Report per-contribution sizes, budget estimates, and warnings in text and JSON.
- [x] **F22 — Stored-request replay** (M2) (after `F15`)
  - [x] **S57** — Implement `servo session inspect request <session> <seq>`. Resolve the session and `model.request` event, replay the recorded inputs, and compare the bytes with the original body hash.
  - [x] **S58** — Inspect a committed request from a session another process owns without taking its writer lock.
  - [x] **S59** — Report a missing blob, incompatible encoder, non-request event, or hash mismatch rather than presenting an unverified body as exact.
- [x] **F84 — Full response inspection** (M2) (after `F15`)
  - [x] **S222** — Settle original-wire versus parsed-reply fidelity with the [inspectability requirements](../../product/requirements.md#inspectability) without weakening credential redaction.
  - [x] **S223** — Make the full response available locally for inspection and state its fidelity; distinguish the existing parsed-reply blob from raw wire bytes.
- [x] **F89 — Configuration commands** (M12) (after `F17`) ([CLI](../../../cli/src/config.rs), [writes](../../../core/src/config/write.rs), [keys](../../../core/src/config/keys.rs), [timing](../../../core/src/config/apply.rs), [ADR-0023](../../adr/0023-config-commands-and-overrides.md))
  - [x] **S285** — `servo config get <key>`, `servo config set <key> <value>`, `servo config ls [--json]` (alias `list`), and `servo config unset <key>` read and write the JSONC user config file only, preserving comments, trailing commas, and key order. Every key is writable there, including the user-only keys `S43` forbids in a project override; the command never reads or writes a `.servo.json`. A key is dot-separated, with a segment holding a dot quoted (`models."gpt-4.1"`) or bracketed (`models[gpt-4.1]`); a value is JSON when it parses and text otherwise. A write validates the whole candidate file (schema, values, plugin settings) and a refusal leaves it untouched; `<plugin>.disabled` goes through the `servo plugin enable|disable` path. ([E2E](../../../testing/e2e/scenarios/config-admin.yaml))
  - [x] **S286** — Accept a global, repeatable `-c <key>=<value>` before the command as a per-invocation override in precedence `defaults < user < project < env < -c < dedicated flags`; a `SERVO_*` variable yields to a `-c` of the same key. Unknown or misspelled keys are already rejected unconditionally by the config schema, so this slice adds no strict-mode flag. `-c` and every `servo config` command are refused under `SERVO_BASH`. ([E2E](../../../testing/e2e/scenarios/config-override.yaml))
  - [x] **S287** — Report, for each key a write changes, when a running servo applies it: `after /reload` (the reload refresher rebuilds it), `next session`, or `restart` (read once per process). `-c` is this run's by construction. One table serves the CLI and the TUI. ([table](../../../core/src/config/apply.rs))
  - [x] **S325** — `servo config edit` opens a draft of the user config in `$VISUAL` or `$EDITOR`, validates the JSONC result on save, reports a nonzero editor exit without overwriting the file, keeps a draft that does not validate (or that a concurrent write overtook) and names it, and reports when each changed key applies. ([E2E](../../../testing/e2e/scenarios/config-edit.yaml))
  - [x] **S352** — `/config get|set|list|unset` reads and writes the same JSONC-preserving user config from the TUI, including the user-only keys `S43` forbids in a project override, and names whether a change applies after `/reload`, in the next session, or after a restart. It never applies a change to the running session itself, so nothing reaches the executor or provider mid-turn; `/reload` (idle-only) is what picks up a reload-able change. ([slash command](../../../plugins/tui/src/commands.rs), [E2E](../../../testing/e2e/tests/tui.rs), `config_reads_and_writes_the_user_file_from_the_surface`)
- [x] **F105 — Command surface conventions** (M12) (P2) (after `F89`) ([verb table and inventory test](../../../cli/src/verbs.rs), [E2E](../../../testing/e2e/scenarios/command-aliases.yaml), [TUI E2E](../../../testing/e2e/tests/tui.rs), `list_is_ls_on_the_slash_commands_that_list`)
  - [x] **S377** — Every CLI verb and slash command resolves its conventional aliases to the same operation and lists them in that surface's help rather than hiding them. `list` joins `ls` on `session`, `skill`, `plugin`, and `/plugin` and `/permissions`; `ls` is the leading spelling on every page, `config` included. Other operations (`config unset`, `trust revoke`, `plugin disable`) keep one spelling.
  - [x] **S378** — One inventory test enumerates every CLI verb and slash command with its aliases and help line, so a command added without either fails CI instead of shipping an undocumented spelling. The CLI half reads the table the parser resolves through; the slash half covers command names, aliases, and summaries, and a slash command's sub-verbs are pinned by its own tests.
- [x] **F90 — Environment diagnostics** (M11) (P3)
  - [x] **S288** — `servo doctor [--json]` checks the install, resolved config and its sources, credential presence (never values), workspace trust, terminal capability, and Git, and returns a nonzero status when a check fails.
  - [x] **S289** — Print a bounded, credential-free diagnostic bundle suitable for pasting into a bug report.
  - [x] **S326** — `/changelog` shows the changelog for the running version and reports when the installed changelog is missing rather than showing an empty view.
  - [x] **S372** — `servo --version` (and `-V`) prints the version and build target, for example `0.3.0 (aarch64-apple-darwin)`: the version first, so a script can compare it, then the build target, without resolving config or credentials. It exists without a subcommand so scripts can probe an install. `/changelog` and `servo doctor` report the same version string.
