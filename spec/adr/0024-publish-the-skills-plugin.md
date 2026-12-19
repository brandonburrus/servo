---
type: Architecture Decision Record
title: "ADR-0024: Publish the skills plugin as the tenth crate, and give plugins the workspace"
description: Publish servo-agent-plugin-skills because the CLI links it, and settle how a plugin reads the session's workspace, trust, and slash names.
tags: [spec, adr]
status: draft
generated: { by: "claude-code/opus-5-5", at: "2026-12-17T00:00:00Z" }
---

# ADR-0024: Publish the skills plugin as the tenth crate, and give plugins the workspace

**Status**: Proposed
**Date**: 2026-12-17
**Deciders**: @brandonburrus
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0020](0020-publish-the-context-and-compaction-plugins.md) · [ADR-0022](0022-publish-the-context-files-plugin.md)

## Context

Skills (`F49`) are directories of instructions found on disk and loaded when a
task calls for them. Three things about them the plugin contract could not yet
carry.

- **Where they are depends on the session.** A skill directory is relative to the
  session's project, and a resumed or child session runs in a different directory
  than the process. `Plugin::register` received only the plugin's settings, so a
  plugin that listed a directory had only the process's own working directory to
  read, which is the wrong answer for those sessions.
- **Project skills are repository text the model is told to follow.** A skill is
  instructions, and `skill load` reads the file from the host, outside the sandbox
  the model's own commands run in. [ADR-0017](0017-project-trust-store.md) already
  gates project-scoped registration on trust.
- **Their names come from files.** A skill is typed as `/<name>`, and slash names
  are one namespace where a duplicate stops the build from starting. A repository
  with a skill called `help` would stop every session that opened it.

The CLI links the plugin unconditionally, so `servo-agent` has a path dependency a
registry package cannot resolve unless the plugin is on crates.io, as with
[ADR-0013](0013-publish-the-secrets-plugin.md) and
[ADR-0016](0016-publish-the-sandbox-plugin.md).

## Decision

Publish `servo-agent-plugin-skills` as the tenth crate, and extend the plugin
contract additively so a plugin can read the workspace it is registered for.

- **Published set:** `servo-agent-plugin-skills` sets `publish = true`, keeps the
  `servo-agent` prefix, the FSL-1.1-MIT license, and its own `LICENSE.md`, and
  depends only on `servo-agent-sdk` among workspace crates. It publishes after
  `servo-agent-plugin-context-files` and before `servo-agent`; `scripts/publish-crates.sh`
  and the release skill carry the ten-crate list. The release procedure in
  [ADR-0014](0014-local-releases-with-the-release-skill.md) is otherwise unchanged.
- **Host context:** `PluginConfig::host()` returns a `HostContext` with the
  session's working directory, project root, whether the project is trusted, the
  user's home, and Servo's home. The host builds it from the same config sources a
  session is built from, so a resumed or child session reads its own workspace. The
  home is `HOME` as the session was started with, never the account's, and trust
  is the store's answer, so anything that stops it being read is untrusted.
  `PluginSet::load` and `load_for_administration` pass an empty context; the
  `_in` forms pass a real one.
- **Warnings:** `Registry::warning` lets a plugin report a configured item it
  skipped. The host prints it with the startup warnings, carries it into a reload's
  report, and prefixes it with the plugin's id.
- **Yielding slash commands:** `SlashCommand::yields` marks a command whose name
  comes from the workspace. When another plugin's command holds the same spelling,
  the yielding one is dropped with a warning instead of refusing startup. Two
  commands that do not yield, or two that both yield, are still a conflict.
- **Kinds of command:** `SlashCommand::kind` (default `None`) lets a surface mark
  a command and list those of one kind in a table of their own, and
  `FrontendServices::warn` lets a command give a warning the surface draws as its
  own. `CommandDoc` gains a `kind` field, which is a break for a frontend that
  builds one as a struct literal, so it is now `#[non_exhaustive]` with
  `CommandDoc::new` and `with_*` methods, and a later field is not a break.
- **Sending a turn:** `FrontendServices::submit` queues a turn for the session
  once the command returns, with the same bookkeeping as a typed line. A command
  that fails sends nothing. The default refuses, for a surface with no turn to
  start.
- **Trust:** project skill directories are read only when the project is trusted
  ([ADR-0017](0017-project-trust-store.md)); an untrusted project's skills are
  counted, never opened, and one warning names `servo trust grant`.
- **The standard:** a skill is valid per the
  [Agent Skills specification](https://agentskills.io/specification), checked
  strictly: a skill that breaks a rule is skipped and the rule is reported by
  `servo skill ls`, not loaded and warned about.
- **Invocation fields:** three optional fields that other clients' skills carry
  are honored. `disable-model-invocation` and `user-invocable` are strict
  booleans, because a misspelled one that fell back to the default would leave a
  skill open to the model its author meant to hold back from it; the model's own
  `skill` command refuses a held-back skill, which is guidance and not a
  boundary, since the model can still read the file. `argument-hint` is text for
  a person and is read as written, however it is quoted.

## Alternatives Considered

### Read the process's working directory in the plugin

- **Pros:** No contract change.
- **Cons:** Wrong for every resumed session and every child that starts in another
  directory, and untestable without changing the process's directory.
- **Why rejected:** The session's workspace is the host's to give, not the
  plugin's to guess.

### Fail startup when a skill name collides with a slash command

- **Pros:** No new trait method; collisions are loud.
- **Cons:** A file in a repository can then stop Servo from starting in it, or
  remove a built-in from a person's hands.
- **Why rejected:** Names the build chose and names a workspace chose are not the
  same kind of claim.

### Load project skills in any workspace, as `AGENTS.md` is

- **Pros:** Skills work in a fresh clone with no step.
- **Cons:** A cloned repository could put instructions in the model's prompt and
  have the host read files for it before the person has decided to trust it.
- **Why rejected:** [ADR-0017](0017-project-trust-store.md) already decides that
  a project's own content registers only once the project is trusted.

### One `/skill <name>` slash command instead of one per skill

- **Pros:** No per-skill registration, no yielding.
- **Cons:** Skills are not completed or listed by `/help`, and invoking one costs
  more keystrokes than a name.
- **Why rejected:** Typing the skill's name is what people expect from a skill.

### Fold skills into `servo-agent-core`

- **Pros:** No tenth crate.
- **Cons:** Puts filesystem discovery and a parser for a third-party format in the
  loop's crate, and breaks the rule that capabilities arrive as removable plugins.
- **Why rejected:** The plugin boundary keeps skills removable.

## Consequences

- **Easier:** A plugin that contributes from the workspace reads the right one in
  every session, and a plugin can say what it skipped without printing.
- **Harder:** There are ten crates to publish and hold in step on each bump. A
  skill added to disk reaches a running session only on `/reload`, because the
  catalog is read when the plugin registers. A child whose command filter hides
  `skill` still gets the `skills.index` block, because the host renders every
  plugin's prompt blocks for a child and filters only the command index, so the
  block would name a command the child cannot run.
- **Follow-ups:** Agent definitions move to `S464` under `F54`, which is where
  they have a consumer. `S146` must also stop telling a child about skills it was
  given no `skill` command to load, by dropping the plugin's prompt blocks from a
  child's prompt when the child hosts none of that plugin's commands.

## Revisit When

- A second plugin reads the workspace, so `HostContext` needs more than skills do.
- Skills need to appear without a reload, which asks for a catalog that is not
  frozen with the plugin set.
- The skills plugin stops being a default dependency of `servo-agent`.

## Related

[ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0014](0014-local-releases-with-the-release-skill.md) · [ADR-0016](0016-publish-the-sandbox-plugin.md) · [ADR-0017](0017-project-trust-store.md) · [Tech spec: Extension design notes](../tech/extensions.md) · [Tech spec: Plugin system](../tech/plugin-system.md) · [Roadmap: F49](../ROADMAP.md)
