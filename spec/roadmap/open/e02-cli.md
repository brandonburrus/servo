---
type: Roadmap
title: "E2 CLI: open"
description: "Unfinished features and slices of the CLI epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E2 — CLI: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e02-cli.md](../delivered/e02-cli.md)

- [ ] **F169 — Start and resume options** (M12) (P1) ([ADR-0092](../../adr/0092-a-session-is-found-from-its-checkout.md), [ADR-0094](../../adr/0094-a-closed-session-can-be-moved.md), [spec](../../tech/starting-sessions.md))
  - [ ] **S766** — Resume in the terminal with `servo -r|--resume [SESSION]`, by ID or title, as the same operation as `servo session resume`.
  - [ ] **S767** — Take the ID after a space in `servo run -r ID <task>`, and refuse with exit `2` a lone word that looks like an ID.
  - [ ] **S768** — Find the latest session, and list sessions, from anywhere in the checkout and never from another worktree. It changes what [sessions](../../tech/sessions.md), the [requirements](../../product/requirements.md), and the [journeys](../../product/journeys.md) say of "this directory".
  - [ ] **S769** — Act as if started in another folder with `--cwd DIR`, before any command and after `run`, refused when it would continue a named session, and from a `bash` call.
  - [ ] **S770** — Take `-m`, `--effort`, `--worktree`, and `--no-worktree` on plain `servo`, and `-m`, `--effort`, and `--permissions` when resuming in the terminal.
  - [ ] **S771** — Refuse with exit `2`, before any request, to resume a session whose folder is gone, and give a closed session and its agents another folder with `servo session move <id> <dir>`.
  - [ ] **S772** — Open the terminal and send a message as if typed there, slash commands and `!` included, with `servo -p|--prompt`.
  - [ ] **S773** — Stop a headless run after a time with `servo run --max-time`.
- [ ] **F172 — Further start options** (M12) (P2) (after `F169`) ([ADR-0093](../../adr/0093-a-run-can-be-trusted-without-saving-it.md), [spec](../../tech/starting-sessions.md#further-options))
  - [ ] **S782** — Send what is piped into `servo run` with a task that is an argument, instead of ignoring it.
  - [ ] **S783** — Start or continue a session that cannot write to the project with `--read-only`, held by the sandbox and stored with the session.
  - [ ] **S784** — Continue a copy with `-r --fork`, leaving the original as it is.
  - [ ] **S785** — Start a worktree from another commit with `--worktree --base REF`, without fetching.
  - [ ] **S786** — Take `--agent`, `--attach`, and `--name` on plain `servo`.
  - [ ] **S787** — Start without skills, hooks, MCP servers, instructions, and optional plugins with `--simple`, keeping the sandbox, permission rules, redaction, and budgets.
  - [ ] **S792** — Trust a project for one run with `servo run --trust`, saving nothing.
  - [ ] **S793** — Add permission entries for one run with `servo run --allow` and `--deny`.
- [ ] **F170 — Administration from the shell** (M12) (P2) ([spec](../../tech/surfaces.md#cli-surface))
  - [ ] **S774** — List and remove worktrees with `servo worktree ls|rm`.
  - [ ] **S775** — List what is trusted with `servo trust ls`, and revoke any folder with `servo trust revoke <path>`.
  - [ ] **S776** — Turn one MCP server off and on with `servo mcp enable|disable <name>`.
  - [ ] **S777** — Report one project's usage with `servo usage --here`.
  - [ ] **S778** — Say what decides a command with `servo permissions check`.
  - [ ] **S788** — Show every setting in force and where it came from with `servo config ls --resolved`.
  - [ ] **S789** — Forget a server's login and keep its entry with `servo mcp logout <name>`.
  - [ ] **S790** — Add a server from the JSON its documentation gives with `servo mcp add-json`.
  - [ ] **S794** — Show only the newest sessions with `servo session ls --limit N`.
- [ ] **F174 — Hooks outside a session** (M12) (P3) (after `F170`) ([spec](../../tech/surfaces.md#cli-surface))
  - [ ] **S795** — Run `worktree_remove` hooks for `servo worktree rm`, which refuses while one is configured, by giving hooks a way to run without a session (contract open).
- [ ] **F171 — Shell completions** (M12) (P3) (after `F169`, `F170`) ([spec](../../tech/surfaces.md#cli-surface))
  - [ ] **S780** — Print a completion script for zsh, bash, or fish with `servo completions <shell>`, covering every command, alias, and flag, made from the table of verbs so that it cannot fall behind (contract open).
  - [ ] **S781** — Complete what is stored here, such as session IDs with their titles, models, skills, and MCP servers, without a request to the network or reading a secret (contract open).
- [ ] **F103 — Provider management** (M11) (P2) (after `F13`, `F89`, `F9`, `F126`) ([spec](../../tech/provider-setup.md))
  - [ ] **S557** — Open a guided setup when no model is configured, and with `/provider add`: provider, key, check, and model, writing nothing until the end.
  - [ ] **S528** — Ship fifteen hosted presets and three local ones, with the catalog's other providers searchable and marked untested, so adding one needs only a key.
  - [ ] **S558** — Find Ollama, LM Studio, and llama.cpp when they run on this machine, while setup is open.
  - [ ] **S559** — Choose a provider's API and URL by model, with `api_by_model` and `base_url_by_api`, so a gateway serves each model over its maker's API.
  - [ ] **S360** — Provide `servo provider ls|show|add|rm|test` for scripts, asking nothing and never printing a key or taking one as an argument.
  - [ ] **S361** — List providers and add, remove, and test one with `/provider`, applying a change to the open session at once.
  - [ ] **S362** — Keep a pasted key in the keychain and never in config, and check a key with one free request that tells a bad key, a bad URL, and no network apart, and no credit where the provider can say.
  - [ ] **S363** — Refuse a scripted `servo provider add` whose API no enabled plugin implements or whose name is already configured, and offer `<name>-2` in the guided setup.
  - [ ] **S364** — Open a searchable picker with `/model`, grouped by provider, with window, price, and effort levels, and nothing guessed.
- [ ] **F23 — Session library** (M12) (P2) (after `F19`, `F37`, `F139`) ([spec](../../tech/session-library.md))
  - [ ] **S284** — Search titles, what the owner typed, replies, and commands in every project, with `servo session search` and by typing in `/sessions`, and open a session at the match, with no index.
  - [ ] **S580** — Recall a prompt from any session with `Ctrl+R`, into the field and never sent.
  - [ ] **S60** — Export a session as Markdown, or as its events with `--json`, without changing it, with the secrets Servo knows removed.
  - [ ] **S61** — Archive a session with its agents, hiding it from lists until it is used again.
  - [ ] **S283** — Delete a session and its agents for good with `servo session rm`, after a yes or no that names what is lost, keeping any worktree or branch that holds something, and finishing after a crash. Automatic trimming is defined separately by `F135`.
- [ ] **F135 — Storage and memory limits** (M12) (P2) ([ADR-0061](../../adr/0061-storage-is-trimmed-before-sessions.md), [spec](../../tech/storage.md))
  - [ ] **S443** — Keep stored sessions under `session.storage.limit`, `16GiB` by default, by trimming the extras the owner allows from the least recently used sessions, deleting whole sessions only when set to, and never touching one that is open or kept.
  - [ ] **S566** — Trim the extras of a session unused for 30 days, a number the owner can change, and say what was removed.
  - [ ] **S567** — Show what is stored by kind and trim it on request with `servo storage` and `/storage`, with worktrees listed apart, and protect a session with `/session keep`.
  - [ ] **S568** — Limit an open session's own extras, empty temporary folders, cap every log, stop writing extras while the disk is nearly full, and store only what differs in a changed request.
  - [ ] **S569** — Hold memory to fixed bounds in long sessions and with many agents, and measure it.
- [ ] **F100 — Local automations** (M15) (P3) (after `F136`, `F91`, `F38`) ([ADR-0083](../../adr/0083-automations-run-from-a-small-service.md), [spec](../../tech/automations.md))
  - [ ] **S337** — Define an automation as one file in the owner's Servo home, with what starts it, where it goes, its limits, and the task.
  - [ ] **S338** — Start runs at repeated times or once, from a small service that is there only while an automation is on, and make up for missed times once.
  - [ ] **S732** — Start a run for each new item that a check finds: a script, GitHub, a branch, files, or a session that ends.
  - [ ] **S733** — Send a run to a new session or to one that goes on, or let a small model choose with `dispatch` among the automation's own.
  - [ ] **S340** — Hold every run to the owner's rules and to limits for a run and a day, and wait or refuse when it asks, as the automation says.
  - [ ] **S734** — Let the model propose an automation that the owner sees whole and turns on, and turn one off when its content changes.
  - [ ] **S339** — Add `servo automation` and `/automation`, with a log of every item, where it went, how it ended, and what it cost.
  - [ ] **S779** — Run an automation's check once with `servo automation test`, showing what it finds, starting nothing, and marking nothing as seen.
- [ ] **F157 — `servo rpc`** (M14) (P3) (after `F136`, `F139`) ([ADR-0082](../../adr/0082-native-mac-app-over-servo-rpc.md), [spec](../../tech/rpc.md))
  - [ ] **S717** — Serve a whole app over standard input and output with `servo rpc`: find, watch, open, and end sessions, ask about trust first, and pass each session's own messages on.
  - [ ] **S718** — Make the conversation in the session's host, as blocks that every surface draws, and use them in the terminal.
  - [ ] **S719** — Add what an app cannot read from files: completion of files and arguments, full output, attached files, progress, and startup warnings.
  - [ ] **S720** — Offer config, providers, prompt history, usage, storage, and diagnosis over the same process.
  - [ ] **S721** — Name every event, block, and call in the schema, and generate Swift and TypeScript types from it.
- [ ] **F86 — Surface entry points** (M14) (P3) (after `F46`, `F66`)
  - [ ] **S269** — Route bare `servo` and `servo app` to their surfaces, reporting unavailable surfaces with fixes.
  - [ ] **S358** — Open the Mac app on the current folder with `servo app`, and say where to get it when there is none.
