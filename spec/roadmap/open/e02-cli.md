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

- [ ] **F103 — Provider management** (M8) (P2) (after `F13`, `F89`)
  - [ ] **S360** — `servo provider [ls|show|add|remove|test]` lists the providers the config resolves, shows one provider's API, endpoint, key source, and models without printing a secret, and adds or removes one by writing `providers.<name>`.
  - [ ] **S361** — `/provider [ls|show|add|remove|test]` gives the surface the same operations as `servo provider`, including which provider and model the current session is running and whether a change needs `/reload` or a new session.
  - [ ] **S362** — An added provider's API key is stored by the secrets plugin (`F13`/`S273`) under `provider/<name>` and never in config, which holds at most a key-source reference (`api_key_env` or `api_key_secret`); the provider reports its key source (keychain or environment) and `test` reaches the endpoint once, reporting a bad key, a bad URL, and an unreachable host as distinct results.
  - [ ] **S363** — Refuse a provider the running build has no implementation for, or a name that collides with a configured one, rather than storing a definition nothing can load.
  - [ ] **S364** — `/model` lists models grouped by the configured providers and marks the one in use; a model belonging to a provider added this session is refused with the `/reload` or new-session step that would make it selectable, rather than failing to resolve.
  - [ ] **S528** — Offer presets for known providers, so adding one needs only a key.
- [ ] **F23 — Session library** (M10) (P2) (after `F19`, `F37`)
  - [ ] **S60** — `servo session export <id> [--out FILE]` writes a read-only transcript without changing its source session, and `servo session search <query>` searches within a workspace; both ship as `/session export [--out FILE]` and `/session search <query>` in the TUI.
  - [ ] **S61** — `servo session archive|unarchive` ships with `/session archive|unarchive`; archived sessions stay on disk and are hidden from default listings, and both surfaces report where the session went and how to bring it back. Renaming is `S470`.
  - [ ] **S283** — `servo session delete <id>` ships with `/session delete <id>`; an explicit deletion happens only on a request naming the session, shows exactly what is removed, and refuses without a typed confirmation of that name. Automatic storage-limit pruning is defined separately by `S443`.
  - [ ] **S284** — `servo session search <query>` covers prompt history across sessions and reports each match with its session, turn, and timestamp when the query reaches beyond prompt text.
  - [ ] **S443** — Enforce a configurable total session-storage limit via `session.storage_limit`, a size string accepting SI units (`KB`/`MB`/`GB`/`TB`, powers of 1000) and IEC units (`KiB`/`MiB`/`GiB`/`TiB`, powers of 1024), e.g. `"10mb"` or `"100KiB"` (proposed default `"32GiB"`), by pruning the oldest inactive sessions when stored sessions exceed it; never prune an active or locked session, and report what was removed and how much space it freed.
- [ ] **F100 — Local automations (proposed)** (M20) (P3)
  - [ ] **S337** — Define an automation as a schedule plus a durable prompt that wakes an existing session with its context, stored as inspectable plain data rather than hidden state.
  - [ ] **S338** — Support recurring and one-time triggers with enabled/disabled state, and show the last outcome and the next run time.
  - [ ] **S339** — Provide `servo automation list|add|remove|enable|disable|run` and `/automation [ls|add|remove|enable|disable|run]`, and record every run as an ordinary session event so it can be reviewed and stopped.
  - [ ] **S340** — Bound execution: an automation cannot widen permissions, cannot exceed the limits the owner configured, including those the budgeting plugin (`F12`) enforces when it is installed, and reports a missed run (host asleep, `servo` not running) instead of skipping silently. Requires an ADR, because waking sessions on a timer borders the excluded always-on service.
- [ ] **F91 — Headless run contract extensions** (M19) (P1) (after `F18`)
  - [ ] **S290** — `servo run --max-turns <n>` overrides `budgeting.limits.requests` for the run. A headless run is one Servo turn, so the flag counts model requests, the unit the plugin's `requests` limit already counts: the budgeting plugin (`F12`) stops at it through its own hook, records the budget reason, and returns exit code `4` instead of a model error. With the plugin absent the flag is refused rather than becoming a core cap (after `F12`).
  - [ ] **S291** — `servo run --no-session` runs without persisting a session and refuses to combine with `--resume`.
  - [ ] **S292** — Return a structured final result validated against a supplied schema, failing with a distinct exit code when the answer does not satisfy it.
- [ ] **F86 — Surface entry points** (M14) (P3) (after `F46`)
  - [ ] **S269** — Bare `servo` opens the TUI, `servo app` the desktop app, and `servo web` the web app locally (`S359`); `servo session resume` stays on `tui`. A surface the build does not link, or a plugin the configuration turned off, is reported with that reason and its fix instead of starting a different surface, and an unknown surface is a parse error rather than a runtime refusal.
  - [ ] **S358** — `servo app` launches the desktop app against the current workspace and reuses the session store the CLI uses; a build without the desktop surface or a missing OS runtime dependency is reported with its fix rather than failing obscurely.
