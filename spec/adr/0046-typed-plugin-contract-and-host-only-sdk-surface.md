---
type: Architecture Decision Record
title: "ADR-0046: Typed per-point hooks, a host-only SDK surface, explicit composition, and structured errors"
description: "The SDK plugin contract moves to owned per-point hook traits, hides host construction behind the host feature, composes context policies with explicit wraps and hook order with HookPhase, and separates provider, session, secret, and plugin errors behind stable codes and serializable envelopes."
tags: [spec, adr, plugin, sdk]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T12:00:00Z" }
---

# ADR-0046: Typed per-point hooks, a host-only SDK surface, explicit composition, and structured errors

**Status**: Accepted
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amends**: [ADR-0003](0003-fixed-loop-drivable-sessions.md) · [ADR-0019](0019-model-managed-context-by-edits-and-priority-selection.md) · [ADR-0024](0024-publish-the-skills-plugin.md) · [ADR-0031](0031-price-from-config-then-catalog-and-price-the-cache.md) · [ADR-0044](0044-hook-fault-policy-and-staged-events.md)
**Amended by**: [ADR-0051](0051-stop-kind-and-plugin-cli-verbs.md) · [ADR-0052](0052-sdk-contract-shape.md)

## Context

The plugin contract grew in-process shortcuts. One `Hook` trait took `HookEvent`
by reference and left the point's answer shape to runtime checks, so a wrong
answer disabled the plugin's hooks. Host-only operations (`Registry::new`,
`with_priority`, `into_contributions`, `SessionState` setters, providing the
secret store) lived beside plugin-facing methods, and eleven single-shape
`Registered*` wrappers each wrapped one contribution. One integer ordered hooks,
prompts, commands, and context policies, with selection of a context policy
taking the *highest* priority while prompts and commands took the lowest. One
`Error` enum mixed provider transport, session refusals, and secret failures with
no stable code or wire form. Plugin-specific needs appeared as general seams:
`HostContext::pricing`, `Registry::secrets`, `PluginConfig::layers`, and
`SessionCtx`'s separate model and context-window cells. These are
ARCH-2, ARCH-7, ARCH-8, ARCH-9, and ARCH-10 from the 2026-12-19 code
review.

## Decision

### One owned, typed contract per hook point

Each of the eight hook points has its own trait (`SessionStartHook`,
`SessionEndHook`, `TurnStartHook`, `UserMessageHook`, `ModelRequestHook`,
`ModelResponseHook`, `ToolBeforeHook`, `ToolAfterHook`) taking an owned,
serializable, `#[non_exhaustive]` input with a `new` constructor and returning an
owned, serializable, `#[non_exhaustive]` point-specific answer, optionally
carrying a typed patch (`UserMessagePatch`, `ModelRequestPatch`,
`ToolBeforePatch`, `ToolAfterPatch`). `ToolBefore` gates with `Continue` or
`Deny`, `TurnStart`/`UserMessage`/`ModelRequest` can `Stop`, and observer points
carry no decision. The host applies a patch only on a valid answer; a fault
discards it. This supersedes the untyped `Hook`/`HookEvent`/`HookOutcome` shape
of [ADR-0003](0003-fixed-loop-drivable-sessions.md) and the shared
`Hook::fault_policy` of [ADR-0044](0044-hook-fault-policy-and-staged-events.md):
each point trait has its own `phase()` and `fault_policy()` default, with
gating points `FailClosed` and observer points `FailOpen`.

### Host-only construction lives behind `host`

The SDK keeps one crate ([ADR-0010](0010-publishable-crates.md)) and adds a
non-default `host` feature. `servo_agent_sdk::host` re-exports the construction
and state surface: `Registry` construction and `with_priority`/`plugin_id`/
`into_contributions`, `PluginConfig::new`/`with_extension`/`with_host`,
`SessionState` setters, `BuildInfo`, and the host-held `SecretsSlot`. The
plugin-facing `SecretsHandle` is read-only; a plugin cannot fill the build's
store. Contributions cross the boundary through one `Registered<T: ?Sized>`
wrapper. Settings layers and pricing move behind type-keyed
`Extensions`: the host attaches `PriceTable` or `Vec<SettingsLayer>` and a plugin
reads `HostContext::extension::<T>()` or `PluginConfig::extension::<T>()`.
This amends the host-context contract of
[ADR-0024](0024-publish-the-skills-plugin.md) and the `HostContext::pricing()`
seam of
[ADR-0031](0031-price-from-config-then-catalog-and-price-the-cache.md).

### Order and composition are explicit

Hooks order by `HookPhase` (`Early`, `Normal`, `Late`, `Last`), then plugin id,
then registration order; `Manifest::priority` no longer orders hooks.
Context policies compose through `ContextPolicy::wraps()`, and the host selects
the single outermost registered policy, rejecting empty or duplicate ids, self
or identity wraps, unknown targets, cycles, and more than one unrelated outer
policy at load. `core.edits` and `identity` stay valid wrap targets even when
the `context` plugin is disabled. This supersedes the priority-based selection
of [ADR-0019](0019-model-managed-context-by-edits-and-priority-selection.md);
`Manifest::priority` remains for prompt blocks and the command index.

### One view snapshot and one error taxonomy

`SessionCtx::info()` returns the host-published `SessionView { model, api,
context_window, last_usage, depth }`, replaced whole by
`SessionState::set_view`. `SlashCommand::kind` and `yields` move to
`SlashCommandOptions` passed to `Registry::slash_command_with`. `Error` gains a
stable `ErrorCode` classification and a serializable, secret-free
`ErrorEnvelope` with message, hint, retryability, and provider status;
`ProviderError`, `SessionError`, `SecretError`, and `PluginError` each convert
to and from `Error` through `TryFrom`, so callers match on the domain they hold
instead of stringifying it.

## Alternatives Considered

- **Keep one `Hook` trait with a bigger enum:** rejected; every point keeps
  paying for every other point's fields, and the compiler still cannot check
  that a point's patch is applied only with its valid answer.
- **Split the SDK into several crates:** rejected here for the same reason as
  [ADR-0010](0010-publishable-crates.md); a `host` feature keeps the dependency
  rule while removing host APIs from the default surface.
- **One priority integer with documented per-kind polarity:** rejected; hooks
  need phases and policies need explicit wrapping, and a number lets one plugin
  silently outbid another.
- **Selecting the context policy by registration order instead of rejects:**
  rejected; two unrelated outer policies are a configuration conflict, not a
  race whose winner is the plugin list's order.

## Consequences

- Every hook implementation names its point and its answer type, and adding a
  field to an input or answer is additive while it stays `#[non_exhaustive]`.
- Plugins compile without the `host` feature; only the host and test harnesses
  enable it. The CLI and plugin tests compile with `host` attached where they
  construct the SDK types.
- Enabling `context` beside an unrelated context policy, such as the test
  fixture's, is rejected at load with both plugin ids named. A wrapping policy
  must declare `wraps("core.edits")`.
- The error envelope is the stable wire form; the Rust `Error` variants remain
  an implementation detail behind `kind()` and the domain conversions.
