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

- [ ] **F103 — Provider management** (M10) (P2) (after `F13`, `F89`) ([spec](../../tech/provider-setup.md))
  - [ ] **S557** — Open a guided setup when no model is configured, and with `/provider add`: provider, key, check, and model, writing nothing until the end.
  - [ ] **S528** — Ship fifteen hosted presets and three local ones, with the catalog's other providers searchable and marked untested, so adding one needs only a key.
  - [ ] **S558** — Find Ollama, LM Studio, and llama.cpp when they run on this machine, while setup is open.
  - [ ] **S559** — Choose a provider's API and URL by model, with `api_by_model` and `base_url_by_api`, so a gateway serves each model over its maker's API.
  - [ ] **S360** — Provide `servo provider ls|show|add|rm|test` for scripts, asking nothing and never printing a key or taking one as an argument.
  - [ ] **S361** — Give the surface the same operations with `/provider`, applying a change to the open session.
  - [ ] **S362** — Keep a pasted key in the keychain and never in config, and check a key with one free request that tells a bad key, a bad URL, and no network apart, and no credit where the provider can say.
  - [ ] **S363** — Refuse a provider the running build has no implementation for, or a name that collides with a configured one, rather than storing a definition nothing can load.
  - [ ] **S364** — Open a searchable picker with `/model`, grouped by provider, with window, price, and effort levels, and nothing guessed.
- [ ] **F23 — Session library** (M11) (P2) (after `F19`, `F37`)
  - [ ] **S60** — `servo session export <id> [--out FILE]` writes a read-only transcript without changing its source session, and `servo session search <query>` searches within a workspace; both ship as `/session export [--out FILE]` and `/session search <query>` in the TUI.
  - [ ] **S61** — `servo session archive|unarchive` ships with `/session archive|unarchive`; archived sessions stay on disk and are hidden from default listings, and both surfaces report where the session went and how to bring it back. Renaming is `S470`.
  - [ ] **S283** — `servo session delete <id>` ships with `/session delete <id>`; an explicit deletion happens only on a request naming the session, shows exactly what is removed, and refuses without a typed confirmation of that name. Automatic storage-limit pruning is defined separately by `S443`.
  - [ ] **S284** — `servo session search <query>` covers prompt history across sessions and reports each match with its session, turn, and timestamp when the query reaches beyond prompt text.
  - [ ] **S443** — Enforce a configurable total session-storage limit via `session.storage_limit`, a size string accepting SI units (`KB`/`MB`/`GB`/`TB`, powers of 1000) and IEC units (`KiB`/`MiB`/`GiB`/`TiB`, powers of 1024), e.g. `"10mb"` or `"100KiB"` (proposed default `"32GiB"`), by pruning the oldest inactive sessions when stored sessions exceed it; never prune an active or locked session, and report what was removed and how much space it freed.
- [ ] **F100 — Local automations (proposed)** (M14) (P3)
  - [ ] **S337** — Define an automation as a schedule plus a durable prompt that wakes an existing session with its context, stored as inspectable plain data rather than hidden state.
  - [ ] **S338** — Support recurring and one-time triggers with enabled/disabled state, and show the last outcome and the next run time.
  - [ ] **S339** — Provide `servo automation list|add|remove|enable|disable|run` and `/automation [ls|add|remove|enable|disable|run]`, and record every run as an ordinary session event so it can be reviewed and stopped.
  - [ ] **S340** — Bound execution: an automation cannot widen permissions, cannot exceed the limits the owner configured, including those the budgeting plugin (`F12`) enforces when it is installed, and reports a missed run (host asleep, `servo` not running) instead of skipping silently. Requires an ADR, because waking sessions on a timer borders the excluded always-on service.
- [ ] **F91 — Headless run contract extensions** (M9) (P1) (after `F18`) ([spec](../../tech/visibility.md#headless-runs))
  - [ ] **S290** — Limit what one `servo run` spends, agents included, with `--max-requests`, `--max-tokens`, and `--max-cost`, exiting `4`, and refused without the `budgeting` plugin (after `F12`).
  - [ ] **S291** — `servo run --no-session` runs without keeping a session, cleans up after a crash, and refuses to combine with `--resume`.
  - [ ] **S292** — Return an answer that fits `--output-schema` on models whose provider enforces it, refusing others before anything is sent, and exit `6` when the answer does not fit.
- [ ] **F86 — Surface entry points** (M13) (P3) (after `F46`)
  - [ ] **S269** — Bare `servo` opens the TUI, `servo app` the desktop app, and `servo web` the web app locally (`S359`); `servo session resume` stays on `tui`. A surface the build does not link, or a plugin the configuration turned off, is reported with that reason and its fix instead of starting a different surface, and an unknown surface is a parse error rather than a runtime refusal.
  - [ ] **S358** — `servo app` launches the desktop app against the current workspace and reuses the session store the CLI uses; a build without the desktop surface or a missing OS runtime dependency is reported with its fix rather than failing obscurely.
