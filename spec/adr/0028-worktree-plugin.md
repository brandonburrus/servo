---
type: Architecture Decision Record
title: "ADR-0028: Worktrees are a published plugin, placed by the session manager, inheriting the source's trust"
description: Ship F101 as servo-agent-plugin-worktree, a published crate, with worktree.* settings in place of the reserved session.worktree_root, one host-side creation path behind SessionManager, and a copied trust decision for every worktree Servo creates.
tags: [spec, adr, plugins, sessions, config]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-18T00:00:00Z" }
---

# ADR-0028: Worktrees are a published plugin, placed by the session manager, inheriting the source's trust

**Status**: Accepted, amended by [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)
**Date**: 2026-12-18
**Deciders**: @brandonburrus
**Amends**: [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0017](0017-project-trust-store.md) · [ADR-0020](0020-publish-the-context-and-compaction-plugins.md)
**Amended by**: [ADR-0059](0059-forks-get-a-worktree.md) · [ADR-0072](0072-linked-worktrees-inherit-trust.md) · [ADR-0073](0073-confirmed-forced-worktree-removal.md) · [ADR-0079](0079-a-session-writes-in-its-own-worktree.md) · [ADR-0094](0094-a-closed-session-can-be-moved.md)

## Context

Two sessions in one checkout edit the same files and share one branch.
Automatic worktrees (`F101`) give a session its own linked git worktree on its
own branch, so parallel sessions stop colliding. Four earlier decisions meet
here:

- [ADR-0011](0011-config-shape-and-trust.md) reserved `session.worktree_root` as
  a core key before anything read it.
- [ADR-0013](0013-publish-the-secrets-plugin.md) and
  [ADR-0020](0020-publish-the-context-and-compaction-plugins.md) publish every
  plugin the CLI links, because `cargo publish -p servo-agent` refuses a path
  dependency the registry does not hold.
- [ADR-0017](0017-project-trust-store.md) keys trust by canonical project root,
  and a worktree is its own root. A fresh worktree of a trusted project would
  start untrusted. The TUI would ask about it again, and `servo run` would refuse
  to start in it whenever the project config sets a plugin entry.
- The `macos` executor refuses `git worktree add` and `remove` inside the
  sandbox ([ADR-0015](0015-macos-containment-policy-and-egress.md)). A worktree
  must therefore be created and removed host-side, never through the agent's
  bash.

A session's workspace is fixed when the session is built. A worktree created
"lazily, on the first prompt" therefore means building the session again in
the worktree before anything is committed, and switching the surface to it.

## Decision

### A removable, published plugin

`servo-agent-plugin-worktree` (plugin id `worktree`) holds the git logic:
read-only detection by file reads, and process calls to the `git` binary for
add, remove, status, and switch. It registers `/worktree` and `/branch` through
the registry, so the commands do not depend on the TUI, as `/compact` does not.
Like every plugin, it depends only on `servo-agent-sdk`.

The CLI links the plugin in its composition root and calls the plugin's
library for creation and for the `session ls` branch column. The crate
therefore joins the published set, under the `servo-agent`
prefix and FSL-1.1-MIT with a `LICENSE.md`.
[ADR-0042](0042-published-set-from-manifests.md) derives its membership and
order from the manifests; `scripts/publish-crates.sh` and the release skill
package and check the derived published set.

Disabling the plugin removes the slash commands. The CLI then refuses
`servo run --worktree` and treats `worktree.auto` as off, so a disabled plugin
never creates a checkout.

### Settings are the plugin's entry

The plugin's own top-level entry carries the settings: `worktree.root` (where
worktrees go, default `<SERVO_HOME>/worktrees`) and `worktree.auto` (whether new
sessions get one, default `false`). They replace the reserved
`session.worktree_root`, which no build ever read. `session` stays reserved for
`storage_limit` (`S443`). The entry follows the ordinary plugin rules: a project
layer may set it only with a trust grant.

### The session manager places a session

Every worktree Servo creates goes through one host-side path in `servo-agent`.
It creates the worktree, copies the trust decision, and names what it did.
Three callers reach it: `servo run --worktree` (and `worktree.auto` on a run),
`SessionManager::create` with `WorktreeChoice::New`, and
`SessionManager::before_first_send`.

`before_first_send` is the lazy half. A session created with the default
`WorktreeChoice::Auto` is remembered as deferred. Before a frontend sends that
session's first prompt, the manager may build a replacement in a new worktree
and return it as `Placed::Moved`. The frontend switches to the replacement and
sends the prompt there. The discarded session never committed anything, so it
leaves no log. The manager answers `Placed::Kept` with a note when it runs the
session in place: the directory is not a git checkout, is already a linked
worktree, or has no commit to branch from. Removal is
`SessionManager::remove_worktree`. Liveness for the slash commands is
`SessionManager::holder`, a non-blocking probe of a session's lock. All three
methods have defaults, so an existing manager still compiles.

No event or field records a worktree. The session's `cwd` in `session.created`
is the worktree path, so a resume reopens the session there and never creates a
second one.

### A created worktree inherits the source's trust

When Servo creates a worktree, it sets the new root's trust to match the source
root's: a grant when the source is trusted, a revocation when it is not. Either
write replaces whatever an earlier worktree at the same path left in the store.
Removing a worktree revokes its root. Worktrees remain separate trust projects
as ADR-0017 requires, and Servo makes the decision on the person's behalf only
because the person already made it for the source the worktree came from.

## Alternatives Considered

### Keep the code in existing crates

- **Why rejected:** the TUI and future surfaces can depend only on the SDK.
  Putting the git logic there would grow the SDK past wire types and the plugin
  contract, and making `/worktree` a TUI built-in would take it away from every
  other surface.

### Record the worktree in `session.created`

- **Why rejected:** the recorded `cwd` already says where the session runs, and
  the branch is live git state that a field would let go stale.

### Create the automatic worktree when the session is built

- **Why rejected:** `git worktree add` checks out the whole tree. Doing that on
  every `servo` start is slow on large repositories, and it leaves a checkout
  behind for every session opened and closed without a prompt.

### Leave a new worktree untrusted

- **Why rejected:** a headless run in a fresh worktree of a trusted project
  would refuse to start whenever the project config sets a plugin entry, and the
  TUI would ask about a checkout the person did not choose to open.

## Consequences

- **Easier:** parallel sessions on one repository, each on its own branch,
  without a person running git by hand. A resumed worktree session reopens in its
  worktree.
- **Harder:** every published crate moves in step at each release. Adding `CreateOpts.worktree`
  breaks struct literals of `CreateOpts`, so the release that ships it is a 0.x
  minor bump. A lock probe that lands in the microsecond another process takes
  the lock makes that process's resume report the session locked. Only
  person-typed `/worktree` operations probe.

## Related

[ADR-0011](0011-config-shape-and-trust.md) · [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0017](0017-project-trust-store.md) · [ADR-0020](0020-publish-the-context-and-compaction-plugins.md)
