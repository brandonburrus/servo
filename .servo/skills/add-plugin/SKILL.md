---
name: add-plugin
description: Use when adding a new built-in Servo plugin (a harness plugin, not an Agent Plugin), moving a feature out of core, the CLI, or the terminal crate into its own plugin crate, or renaming or removing a shipped plugin. Also use when asked what a new plugin crate has to touch, or when a plugin builds but is missing from help, docs, or a release.
---

# Add a plugin

A plugin is one crate under `plugins/<name>/` that depends only on `servo-agent-plugin-sdk`. Most of the work outside the crate is registration that no compiler checks, so follow the list in order. `plugins/btw/` is the smallest complete example.

## Before writing code

1. **Settle the contract.** Write the plugin id, commands, slash commands, config keys, hooks, events, and any new SDK item into the spec. They need no review, but what the plugin shows in the TUI or an app does: get the owner's yes first, on a mock when it is large. If a command would trouble the agent or expose secrets, decide how agent bash calls are refused.
2. **Decide where the logic belongs.** A plugin adds commands, hooks, providers, executors, context policies, and frontends. It does not run its own loop, mutate conversation directly, or define a model-facing tool. A missing seam is an SDK change, not a dependency on core.
3. **Write the ADR and the roadmap entry.** Use the `edit-spec` skill, and the `sync-main` skill right before opening the PR: `main` often takes an ADR number or an ID while a branch is open.

## The crate

1. Create `plugins/<name>/` with `Cargo.toml`, `LICENSE.md` (copy the root file), and `src/lib.rs`. Copy the manifest from `plugins/btw/Cargo.toml`: workspace fields, `license = "FSL-1.1-MIT"`, `[lints] workspace = true`, and the `host` feature of the SDK only under `[dev-dependencies]`. Once it is a workspace member, `task readmes` writes its `README.md` for crates.io.
2. Export `pub const ID: &str` and `pub fn plugin() -> Arc<dyn Plugin>`. The id is also the config key, so it uses underscores (`context_files`) where the crate name uses hyphens.
3. Keep `register` passive. The host also calls it for listings and throws the registry away, so open no connection, start no process, and write no file there.
4. Validate the plugin's own settings block and reject unknown keys: core reserves only `disabled` and `hook_timeout_s` in it. Name a key in `core/src/config/schema.rs` only when it needs a trust scope or reload timing of its own, as the `mcp` block does. A plugin with no settings calls `config.expect_no_settings()?`. Either way, return the block's schema from `Plugin::config_schema` and run `task docs:config`: a closed empty object, or `settings_schema::<T>()` of the type that reads the settings. That one goes behind a `schema` feature (copy `plugins/jobs/Cargo.toml`) that `cli/Cargo.toml` enables under `[dev-dependencies]` only, and the sample in `cli/src/plugins/config_schema_tests/user.json` gets the block.
5. Keep no process-global state. `/reload` registers again and expects a fresh plugin.
6. Put per-session files under `SessionCtx::plugin_dir()` or `SessionHandle::plugin_dir(id)`, and create the directory yourself, never at the session directory's top level. The host creates nothing there, a fork does not copy it, and the `macos` executor write-denies it, so the plugin can trust what it finds ([ADR-0034](../../../spec/adr/0034-checkpoints-plugin.md)).
7. If a hook changes or reads tool output, set its priority against the secrets redactor (`tool_after`, priority 100): text added after it is not redacted.

## Register it

| File | Change |
|---|---|
| `Cargo.toml` | `[workspace] members`, and `[workspace.dependencies]` with a path and the current version |
| `cli/Cargo.toml` | The dependency |
| `cli/src/plugins.rs` | One line in `builtins()`, which is the load order. Gate it with a feature if the default build leaves it out |
| `cli/src/plugins/tests.rs` | A test that the build links it |
| `plugins/tui/src/commands.rs` | A slash command's place in `LISTED`, the order of `/help` and completion. One added to the `tui` or `commands` plugin also needs a place in `OFFERED`, the order `/help <partial>` completes in |

A crate ships unless its manifest sets `publish = []`. Set `publish = true` and stop there: `scripts/publish-plan.py` derives the release set and order, so add no crate name or count to a script, a doc, or the release skill. A new crate needs the owner's explicit approval before you add it. The release workflow can only add versions to a crate that exists, so the owner also has to publish a first version by hand and set up trusted publishing: see "New crate" under Recovery in the `release` skill. Say so in the pull request.

## Document it

- `spec/ARCHITECTURE.md`: a row in the crate map.
- `spec/tech/plugin-system.md`: a row in the built-in plugin table, and a section if it has a contract of its own.
- `docs/content/latest/reference/built-in-plugins/<name>.mdx`, and rows in `reference/built-in-plugins.mdx` and `customize/plugins.mdx`. A slash command also gets `reference/slash-commands/<command>.mdx` and a row in `reference/slash-commands.mdx`. `reference/configuration/config-json.mdx` names every default plugin id. Use the `docs-prose` skill.
- `docs/src/lib/page-icons.ts`: an icon for each new page. A missing one silently falls back to a generic file icon.
- `plugins/<name>/AGENTS.md` only when the plugin has rules a reader would break without it.

## Verify

1. `task deps:rule`: the plugin links the SDK and nothing else of Servo's.
2. `task verify:changed`: the new manifest and the lockfile add the audits and invariants to the crate's own checks. The full gate runs in CI.
3. `task coverage`: the new crate has an 85% floor from its first commit.
4. `task test:e2e`: include a scenario that uses the plugin and one with `<id>.disabled=true`. A longer `/help` can push rows off the 24-row test terminal in `testing/e2e/tests/tui.rs`.
5. `task docs:check` and `task spec:check`.
6. Run the built binary: `servo plugin ls` lists it, and its command works in a real session.

## Removing or renaming one

Work through the same tables in reverse. The published crate and its versions stay on crates.io, and a stored session or a user's config may still name the old id, so decide what an old id does and say so in the spec. Before 1.0 it may simply stop working.
