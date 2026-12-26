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
  - [x] **S42** — Load JSONC config, layer environment and CLI values, resolve roles, and resume using the stored workspace.
  - [x] **S43** — Refuse project overrides of security, telemetry, session-behavior, and plugin settings; report file and remedy.
  - [x] **S44** — Resolve model roles and endpoints before starting, failing early on missing configuration or credentials.
  - [x] **S45** — Show the short command index with `servo --help`, `servo -h`, or `servo help`.
  - [x] **S217** — Provide topic help through `servo help <command> [subcommand...]` and `--help`.
- [x] **F18 — Headless execution** (M1) ([runner](../../../cli/src/run.rs), [entry point](../../../cli/src/main.rs))
  - [x] **S46** — Run `servo run <task|->` headlessly with documented exit codes `0` through `3`.
  - [x] **S47** — With `servo run --json <task|->`, reserve stdout for JSON lines and leave diagnostics on stderr.
  - [x] **S48** — Support `servo run -r|--resume[=ID]` continuing an explicit or newest workspace session.
  - [x] **S49** — Run without invoking a TUI frontend, even when that plugin is disabled.
  - [x] **S218** — Use `servo run --no-stream <task|->` to request a complete response instead of SSE deltas.
  - [x] **S397** — Draw streaming reply deltas as they arrive while `--no-stream` and `--json` preserve equivalent output.
  - [x] **S219** — Use `servo run -q <task|->` or `servo run --quiet <task|->` to suppress progress without suppressing failures.
  - [x] **S220** — Add `servo run -m|--model <model>` to select a configured model for new or resumed tasks.
- [x] **F19 — Session discovery and interactive entry points** (M1) ([sessions](../../../cli/src/sessions.rs), [manager](../../../cli/src/manager.rs))
  - [x] **S50** — List workspace sessions newest first with `servo session [ls]`, supporting `--all` and `--json`.
  - [x] **S51** — Restore a unique session by ID or prefix in `servo session resume`, reporting ambiguity or lock errors.
  - [x] **S52** — Skip unreadable entries with diagnostics and preserve the newest-session ordering when cached metadata is stale.
  - [x] **S221** — Open a fresh interactive session from bare `servo`, pointing to `servo run` when TUI is disabled.
- [x] **F20 — Plugin diagnostics** (M1) ([plugin listing and routing](../../../cli/src/plugins.rs), [scenarios](../../../testing/e2e/tests/scenarios.rs))
  - [x] **S53** — List installed plugins, enablement, and contributions with `servo plugin [ls] [--json]`.
- [x] **F21 — Prompt inspection** (M1) ([CLI report](../../../cli/src/inspect.rs))
  - [x] **S55** — `servo session inspect --system-prompt [--json]` renders the prompt, command index, and tool schema without a configured model.
  - [x] **S56** — Report per-contribution sizes, budget estimates, and warnings in text and JSON.
- [x] **F22 — Stored-request replay** (M2) (after `F15`)
  - [x] **S57** — Add `servo session inspect request` to replay and verify a recorded request against its body hash.
  - [x] **S58** — Inspect a committed request from a session another process owns without taking its writer lock.
  - [x] **S59** — Report a missing blob, incompatible encoder, non-request event, or hash mismatch rather than presenting an unverified body as exact.
- [x] **F84 — Full response inspection** (M2) (after `F15`)
  - [x] **S222** — Settle original-wire versus parsed-reply fidelity with the [inspectability requirements](../../product/requirements.md#inspectability) without weakening credential redaction.
  - [x] **S223** — Expose the full response locally for inspection while distinguishing parsed blobs from raw wire bytes.
- [x] **F89 — Configuration commands** (M13) (after `F17`) ([CLI](../../../cli/src/config.rs), [writes](../../../core/src/config/write.rs), [keys](../../../core/src/config/keys.rs), [timing](../../../core/src/config/apply.rs), [ADR-0023](../../adr/0023-config-commands-and-overrides.md))
  - [x] **S285** — Add `servo config get|set|ls|unset` preserving JSONC, comments, order, and validating complete files. ([E2E](../../../testing/e2e/scenarios/config-admin.yaml))
  - [x] **S286** — Add repeatable `-c <key>=<value>` overrides below dedicated flags and refuse them under `SERVO_BASH`. ([E2E](../../../testing/e2e/scenarios/config-override.yaml))
  - [x] **S287** — Report whether each changed config key applies after `/reload`, next session, or restart. ([table](../../../core/src/config/schema.rs))
  - [x] **S325** — Add `servo config edit` opening an editor, validating JSONC, preserving failed drafts, and reporting apply timing. ([E2E](../../../testing/e2e/scenarios/config-edit.yaml))
  - [x] **S352** — Add `/config get|set|list|unset` over the same user file without applying changes to the running session. ([slash command](../../../plugins/commands/src/config.rs), [E2E](../../../testing/e2e/tests/tui.rs))
- [x] **F105 — Command surface conventions** (M13) (P2) (after `F89`) ([verb table and inventory test](../../../cli/src/verbs.rs), [E2E](../../../testing/e2e/scenarios/command-aliases.yaml), [TUI E2E](../../../testing/e2e/tests/tui.rs), `list_is_ls_on_the_slash_commands_that_list`)
  - [x] **S377** — Resolve conventional command aliases everywhere and list them in each surface’s help.
  - [x] **S378** — Test one command inventory covering every CLI verb and slash command, its aliases, and help line.
- [x] **F90 — Environment diagnostics** (M12) (P3)
  - [x] **S288** — Add `servo doctor [--json]` checking install, configuration, credentials, trust, terminal, and Git.
  - [x] **S289** — Print a bounded, credential-free diagnostic bundle suitable for pasting into a bug report.
  - [x] **S326** — Add `/changelog` showing the running version’s changelog or reporting a missing file.
  - [x] **S372** — Print version and build target from `servo --version` and `-V` without resolving config.
- [x] **F150 — Agent access to Servo** ([`servo docs`](../../../cli/src/docs.rs), [prompt entry](../../../cli/src/app.rs), [person commands](../../../core/src/session/person_shell.rs), [dispatcher](../../../core/src/dispatch.rs), [redaction](../../../core/src/plugins.rs), [ADR-0074](../../adr/0074-person-commands-and-learned-secrets.md), [ADR-0075](../../adr/0075-the-manual-is-built-in.md))
  - [x] **S670** — Run `!` commands without the `SERVO_BASH` marker, so nothing a person may run is refused to them.
  - [x] **S671** — Have `servo secret get` inside a session name the secret to it before printing, so the output shows the redaction marker; refuse to print when the session cannot learn it.
  - [x] **S672** — Name the session a command runs inside with `servo session rename --current <name>`.
  - [x] **S673** — Put `servo` on the session shell's `PATH` and list it in the system prompt's command index.
  - [x] **S674** — Read and search the built-in manual with `servo docs`, `servo docs <page>`, and `servo docs --grep <text>`; exit 1 when nothing is found.
  - [x] **S675** — Publish each current docs page as Markdown beside its address, indexed by `llms.txt`.
  - [x] **S676** — Tell the model in the `job` summary to prefer a background job over `sleep`.
  - [x] **S677** — List every MCP tool with `mcp-<server> --all`, and offer close names when `--grep` matches nothing.
- [x] **F152 — Config JSON Schema** (after `F89`) ([generator](../../../core/src/config/schema/json.rs), [published file](../../../docs/public/config.json), [test](../../../cli/src/plugins/config_schema_tests.rs), [ADR-0077](../../adr/0077-generated-config-schema.md))
  - [x] **S700** — Publish a JSON Schema of `config.json` and `.servo.json` at getservo.dev/config.json, written from core's key tree, with a test that fails when the committed file drifts and `task docs:config` to rewrite it.
  - [x] **S701** — Let each plugin describe its config block with `Plugin::config_schema`, derived for the built-ins from the types that read their settings, with no `schemars` in a release binary.
  - [x] **S702** — Start a config file Servo creates with the `$schema` line, so an editor checks it from the first edit.
- [x] **F91 — Headless run contract extensions** (M9) (P1) (after `F18`, `F54`) ([spec](../../tech/visibility.md#headless-runs), [runner](../../../cli/src/run.rs), [answer](../../../cli/src/answer.rs), [unsaved runs](../../../cli/src/unsaved.rs), [E2E](../../../testing/e2e/tests/headless/main.rs))
  - [x] **S290** — Limit what one `servo run` spends, agents included, with `--max-requests`, `--max-tokens`, and `--max-cost`, exiting `4`, and refused without the `budgeting` plugin (after `F12`).
  - [x] **S291** — `servo run --no-session` runs without keeping a session, cleans up after a crash, and refuses to combine with `--resume`.
  - [x] **S292** — Return an answer that fits `--output-schema` on models whose provider enforces it, refusing others before anything is sent, and exit `6` when the answer does not fit.
- [x] **F169 — Start and resume options** (M12) (P1) ([ADR-0092](../../adr/0092-a-session-is-found-from-its-checkout.md), [ADR-0094](../../adr/0094-a-closed-session-can-be-moved.md), [spec](../../tech/starting-sessions.md), [args](../../../cli/src/args.rs), [move](../../../cli/src/sessions/moving.rs), [resume tests](../../../testing/e2e/tests/resume.rs), [move tests](../../../testing/e2e/tests/session_move.rs))
  - [x] **S766** — Resume in the terminal with `servo -r|--resume [SESSION]`, by ID or title, as the same operation as `servo session resume`.
  - [x] **S767** — Take the ID after a space in `servo run -r ID <task>`, and refuse with exit `2` a lone word that looks like an ID.
  - [x] **S768** — Find the latest session, and list sessions, from anywhere in the checkout and never from another worktree. It changes what [sessions](../../tech/sessions.md), the [requirements](../../product/requirements.md), and the [journeys](../../product/journeys.md) say of "this directory".
  - [x] **S769** — Act as if started in another folder with `--cwd DIR`, before any command and after `run`, refused when it would continue a named session, and from a `bash` call.
  - [x] **S770** — Take `-m`, `--effort`, `--worktree`, and `--no-worktree` on plain `servo`, and `-m`, `--effort`, and `--permissions` when resuming in the terminal.
  - [x] **S771** — Refuse with exit `2`, before any request, to resume a session whose folder is gone, and give a closed session and its agents another folder with `servo session move <id> <dir>`.
  - [x] **S772** — Open the terminal and send a message as if typed there, slash commands and `!` included, with `servo -p|--prompt`.
  - [x] **S773** — Stop a headless run after a time with `servo run --max-time`.
- [x] **F172 — Further start options** (M12) (P2) (after `F169`) ([options](../../../cli/src/args.rs), [end-to-end tests](../../../testing/e2e/tests/start_options.rs), [ADR-0093](../../adr/0093-a-run-can-be-trusted-without-saving-it.md), [spec](../../tech/starting-sessions.md#further-options))
  - [x] **S782** — Send what is piped into `servo run` with a task that is an argument, instead of ignoring it.
  - [x] **S783** — Start or continue a session that cannot write to the project with `--read-only`, enforced by the sandbox where it can be, with a warning where not, and stored with the session.
  - [x] **S784** — Continue a copy with `-r --fork`, leaving the original as it is.
  - [x] **S785** — Start a worktree from another commit with `--worktree --base REF`, without fetching.
  - [x] **S786** — Take `--agent`, `--attach`, and `--name` on plain `servo`.
  - [x] **S787** — Start without skills, hooks, MCP servers, instructions, and optional plugins with `--simple`, keeping the sandbox, permission rules, redaction, and budgets.
  - [x] **S792** — Trust a project for one run with `servo run --trust`, saving nothing.
  - [x] **S793** — Add permission entries for one run with `servo run --allow` and `--deny`.
- [x] **F170 — Administration from the shell** (M12) (P2) ([spec](../../tech/surfaces.md#cli-surface), [config](../../../core/src/config/resolved.rs), [MCP](../../../plugins/mcp/src/surface.rs), [trust tests](../../../testing/e2e/tests/trust.rs), [MCP tests](../../../testing/e2e/tests/mcp.rs))
  - [x] **S774** — List and remove worktrees with `servo worktree ls|rm`.
  - [x] **S775** — List what is trusted with `servo trust ls`, and revoke any folder with `servo trust revoke <path>`.
  - [x] **S776** — Turn one MCP server off and on with `servo mcp enable|disable <name>`.
  - [x] **S777** — Report one project's usage with `servo usage --here`.
  - [x] **S778** — Say what decides a command with `servo permissions check`.
  - [x] **S788** — Show every setting in force and where it came from with `servo config ls --resolved`.
  - [x] **S789** — Forget a server's login and keep its entry with `servo mcp logout <name>`.
  - [x] **S790** — Add a server from the JSON its documentation gives with `servo mcp add-json`.
  - [x] **S794** — Show only the newest sessions with `servo session ls --limit N`.
- [x] **F171 — Shell completions** (M12) (P3) (after `F169`, `F170`) ([spec](../../tech/surfaces.md#shell-completions), [answers](../../../cli/src/completions.rs), [verb table](../../../cli/src/verbs.rs), [E2E](../../../testing/e2e/tests/completions.rs))
  - [x] **S780** — Print a completion script for zsh, bash, or fish with `servo completions <shell>`, covering every command, alias, and flag, made from the table of verbs so that it cannot fall behind.
  - [x] **S781** — Complete what is stored here, such as session IDs with their titles, models, skills, and MCP servers, without a request to the network or reading a secret.
