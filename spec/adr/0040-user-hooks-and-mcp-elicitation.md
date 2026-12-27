---
type: Architecture Decision Record
title: "ADR-0040: User hooks run command and HTTP handlers across the session lifecycle, and MCP elicitation reaches the owner"
description: Ship user-configurable hooks as the published hooks plugin over 21 hook points and 18 configurable events, add MCP elicitation with hook veto, and publish servo-agent-plugin-hooks.
tags: [spec, adr, plugins, hooks, releases]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T00:00:00Z" }
---

# ADR-0040: User hooks run command and HTTP handlers across the session lifecycle, and MCP elicitation reaches the owner

**Status**: Accepted
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amended by**: [ADR-0090](0090-a-hook-may-answer-without-reading-its-input.md) · [ADR-0102](0102-hooks-that-steer-the-model.md) · [ADR-0113](0113-a-configured-hook-can-run-without-a-session.md)
**Amends**: [ADR-0013](0013-publish-the-secrets-plugin.md) · [ADR-0017](0017-project-trust-store.md) · [ADR-0038](0038-publish-the-jobs-plugin.md)

## Context

`F45` shipped internal plugin hooks over 8 points, `HookEvent`, and an exhaustive
`HookOutcome { Continue, Stop, Deny }`. `F51` needs a user-configurable way to
observe and veto session behavior without writing a Rust plugin: a `hooks.handlers`
list of command or HTTP handlers with bounded timeouts, a broad lifecycle event
set, permission-request participation, and visible completion reporting. The
same turn also exposed a product gap: MCP servers may ask the owner a question
through elicitation, and neither the owner nor a policy had a safe path for it.

The existing contract blocks this work in three ways. `HookPoint` and
`HookOutcome` are exhaustive, so adding points or outcomes breaks plugins;
`HookOutcome` cannot express permission allow/ask/block or distinguish block
reasons; and hook faults disable a whole plugin for the session, which is too
coarse for a user handler that timed out once. `notification` was planned as a
configurable event but has no producer in this build, and a `file_changed`
event has no settled producer either.

## Decision

### Configurable events and hook points

`HookPoint` becomes `#[non_exhaustive]` with 21 snake_case points:
`session_start`, `session_end`, `turn_start`, `user_message`, `model_request`,
`model_response`, `tool_before`, `tool_after`, `headless`,
`instructions_loaded`, `turn_end`, `interrupt`, `pre_compaction`,
`post_compaction`, `permission_request`, `worktree_create`, `worktree_remove`,
`pre_model_switch`, `post_model_switch`, `mcp_elicitation`, and
`mcp_elicitation_result`.

Eighteen points are configurable in `hooks.handlers`; `turn_start`,
`model_request`, and `model_response` remain internal plugin points.
`notification` is removed from the planned event set because no producer exists
to make it honest, and `file_changed` is deferred until a producer has a
well-defined event. Each configurable event has a matcher subject and a fixed
verdict authority:

- **Observe only:** `headless`, `instructions_loaded`, `session_start`,
  `session_end`, `turn_end`, `interrupt`, `tool_after`, `post_compaction`,
  `post_model_switch`, `mcp_elicitation_result`. Their subject is the approval
  policy, path, source, reason, tool name, trigger, target, or server. Decisions
  are ignored.
- **Block-capable:** `user_message` (prompt text), `tool_before` (tool name),
  `pre_compaction` (trigger), `permission_request` (kind: sandbox escalation or
  MCP elicitation), `worktree_create` (name or `"auto"`), `worktree_remove`
  (path), `pre_model_switch` (target `<provider>/<model>`), and
  `mcp_elicitation` (server). A `block` prevents the action and carries a reason
  that reaches the person or model where the seam has room for one; an
  observation event ignores a block.

`HookOutcome` becomes `#[non_exhaustive]`:
`Continue`, `Stop { reason }`, `Deny { reason }`, `Allow { reason }`,
`Ask { reason }`, and `Block { reason }`. A point accepts only the outcomes its
table permits; anything else is a fault. `HookPayload` carries a serialized
`hook_event_name`, the event's subject and event-specific fields, and is
redacted through the session's redaction boundary before a configured handler
sees it.

### Command and HTTP handlers

`hooks.handlers` is a strict list. Each entry selects one of the 18 `event`
names, a `type` (`command` or `http`), a `matcher` regular expression over the
event subject, and `timeout_s` in 1..=600 (default 30). Unknown keys and invalid
entries fail naming the file and key for active layers. The user config layer
and then the project layer are concatenated through the per-file `SettingsLayer`s;
an untrusted project's whole layer is skipped and the user layer still applies.
The host-owned `hooks.hook_timeout_s` sets an upper bound for all handlers and
is refused in project config. Handler ids are `command#<index>` or
`http#<index>`.

- **Command:** `command` is an absolute path run directly, never through a
  shell, with `args` and an allowlisted environment (`PATH`, `HOME`, `TMPDIR`,
  `TMP`, `TEMP`, `USER`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`, `SYSTEMROOT`,
  `PATHEXT`). The JSON payload is written to stdin. Exit 0 parses JSON stdout
  (blank or non-JSON is success); exit 2 on a block-capable event blocks with a
  bounded stderr reason and is otherwise an error; another exit, a spawn
  failure, or a closed stdin is a non-blocking handler error. stdout and stderr
  are capped at 1 MiB, overflow being a non-blocking handler error.
- **HTTP:** one POST with the redacted JSON payload, only configured headers,
  no proxy, no redirects. A 2xx response parses JSON; non-2xx, transport
  failure, timeout, and schema errors are non-blocking handler errors. A header
  is a literal string or `{"secret": "<name>"}` resolved through
  `SecretsHandle` under the same logical-name rules as MCP headers, so config
  never holds a credential.

A handler returns recognized decision fields: `decision: "block"` with
`reason` on block-capable events; `hookSpecificOutput.permissionDecision`
(`allow`, `deny`, `ask`, `defer`) with `permissionDecisionReason` on
`permission_request`; `deny` on `tool_before`; `permissionDecision: "deny"` on
`mcp_elicitation`; and `continue: false` with `stopReason` on block-capable
events. `additionalContext`, `updatedInput`, `systemMessage`, and unknown fields
are ignored. A non-object or a payload with no recognized field is a no-op;
invalid recognized values are handler errors.

### Runtime contract

Startup and resume announce `headless` when `ApprovalReport::asks` is false
(including `servo run` and children), one
`instructions_loaded` per source, then `session_start`. A turn fires
`user_message` before the message commits, `turn_start` internally, the work,
and `turn_end` after the terminal commit; an interruption fires `interrupt`
before the terminal commit and `turn_end` after it. Ending while a turn runs
fires `interrupt`, `turn_end`, then `session_end`; ending idle fires only
`session_end`. Reload fires the internal `SessionEnd` for the old session,
rebuilds the prompt, and fires `instructions_loaded` and `session_start` with
source `reload`, without a user `session_end`.

Internal plugin hooks run first in priority order, then configured handlers in
merged config order, on read-only serialized copies of the payload. Handlers are
sequential per event, and the first blocking verdict short-circuits the rest.
Core owns each handler's timeout, cancellation, and completion. A timeout or
panic disables only that handler until reload; spawn, exit, transport, non-2xx,
and schema errors fail open for that invocation and leave it enabled. Operation
cancellation aborts in-flight handlers; terminal events (`interrupt`,
`turn_end`, `session_end`) run after cancellation with their own timeout.
A reentrant seam avoids a mailbox deadlock when automatic compaction fires at
turn start.

Blocking a `user_message` ends the turn before the prompt commits and emits a
`warning` with code `user_message_blocked` naming the plugin and reason, while a
`stop` verdict puts that plugin on the turn as `stopped_by`; a refused steered
input also commits `steer.refused` for its turn so the surface removes only that
line from its steering dock. Compaction fires `pre_compaction` before a manual or automatic compaction and
`post_compaction` only after a committed `Compacted` edit, never for `Nothing`
or errors; a manual block reports its reason and an automatic block skips
silently. Worktree hooks fire before `user_message` for automatic placement and
after confirmation and safety checks for removal; a block retains the worktree
and branch. Pre-session CLI worktree creation is out of scope. Model switching
is asynchronous at the session/actor boundary, resolves and validates the
target (including no-op switches) before `pre_model_switch`, leaves the model
unchanged on a veto, and hooks every production switch path. Permission
`allow` grants only an offered `Capabilities` once (`AllowOnce`) and never
unsandboxed execution; with no offer it falls through, `deny` refuses, and
`ask`, `defer`, or a handler error fall through to the owner or headless policy.
A failure never allows.

### Completion reporting and fault semantics

A configured handler invocation emits one `hook.completed` before its verdict is
acted on, including no-ops, errors, and timeouts, carrying `event`, `handler`,
`outcome` (`continued`, `stopped`, `denied`, `allowed`, `asked`, `error`,
`timeout`), `duration_ms`, and an optional redacted `reason`. The event is not a
transcript message. Plugin hooks keep `plugin.error { plugin, point, message }`
and the fault policy of
[ADR-0044](0044-hook-fault-policy-and-staged-events.md), under which gating
hooks fail closed; configured handlers fail open on `Err` and are disabled only
for panic or timeout until reload (`clear_handlers()`).

### MCP elicitation

The MCP client advertises form and URL elicitation. A server request commits
`mcp.elicitation.requested` with a redacted message, then `mcp_elicitation`
hooks (a `deny` or block declines with source `hook`), then the owner or a
no-owner policy (`no_owner`); an unsupported mode is declined with
`unsupported_mode`. URL mode asks accept/decline without launching a browser;
a missing URL is `missing_url`. Form mode supports string (`minLength`,
`maxLength`), number/integer (`minimum`, `maximum`), boolean, enum (`enum`,
`enumNames`, `oneOf` const), `title`, `description`, and `propertyOrder`;
invalid or unsupported schemas are declined with `invalid_schema` or
`unsupported_schema`. Three invalid answers retry and then decline with policy
`invalid_answer`. An accepted result records field names only
(`accepted_fields`). `mcp.elicitation.resolved` carries `server`, `request_id`,
`mode`, `action` (`accept`, `decline`, `cancel`), `source`
(`user`, `hook`, `policy`, `cancel`), and optional `reason`; then the result
hook `mcp_elicitation_result` fires. Drop, interrupt, surface teardown, resume,
and fork cancel pending elicitations with reason `cancelled` or the log-failure
reason; recovery closes an open request as `cancel`; fork treats hook and
elicitation events as non-transcript.

### Seams and publication

A configured handler implements `ConfiguredHook` (point, handler id, timeout,
and a `call` over a read-only `HookPayload`) and is registered with
`Registry::hook_configured`, beside the typed per-point plugin traits of
[ADR-0046](0046-typed-plugin-contract-and-host-only-sdk-surface.md), so plugin
hooks and configured handlers share one chain. `HookRunner` offers `fire` and
`elicit`. Core serialises at `HookPoint` and the SDK carries the wire schemas. Approvals add
`ApprovalBy::Hook`, and `ESCALATION_KIND = "sandbox.escalation"` names the
escalation kind.

Publish `servo-agent-plugin-hooks`, after
`servo-agent-plugin-jobs` and before `servo-agent`, FSL-1.1-MIT, with
`commands`, the hook chain, and its configuration. `scripts/publish-crates.sh`,
the release skill, `AGENTS.md`, `spec/ARCHITECTURE.md`, `spec/tech/quality.md`,
and their docs copies track the published set.

For project trust (`ADR-0017`), an untrusted project's `hooks.handlers` layer is
skipped as a whole and `servo config` refuses to write an untrusted project
file. Trust is bound to the project's content
([ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md)), so a
changed `hooks` block is asked about again. An approved handler still runs with
the user's privileges. That risk is accepted with this decision because a
trusted repository already controls that checkout's agent instructions and
commands; docs state the privilege plainly.

## Alternatives Considered

### Keep `HookOutcome` exhaustive and add a separate configurable-handler enum

- **Pros:** No breaking SDK change.
- **Cons:** Two verdict models, two dispatch paths, and no way to extend points
  without a breaking change later.
- **Why rejected:** A single `#[non_exhaustive]` outcome and one chain keep
  internal plugins and user handlers on the same short-circuit and fault rules.

### Disable a whole plugin when a configured handler fails

- **Pros:** Simpler fault rule.
- **Cons:** One bad command handler turns off every handler in the same block,
  including unrelated events.
- **Why rejected:** Configured handlers are independent user entries; a
  timeout or panic disables only that handler until reload, while `Err` fails
  open.

### Keep `notification` and ship `file_changed` speculatively

- **Pros:** Matches the old roadmap text.
- **Cons:** No producer exists, so the events would be permanently silent or
  misleading.
- **Why rejected:** The event set states what the build produces; both wait
  until their producers are designed.

### Let permission hooks allow directly

- **Pros:** Fewer round trips.
- **Cons:** A handler could widen privileges beyond the sandbox or grant an
  escalation the user did not see.
- **Why rejected:** `allow` only consumes an offered capability once and never
  unsandboxes; no offer means fall through to the owner or policy.

## Consequences

- **Easier:** Users can observe and veto session behavior from config, MCP
  elicitation has an owner path and hook veto, every handler invocation is
  visible in `hook.completed`, and handlers fail open without disabling the
  plugin.
- **Harder:** The SDK additions (`HookPoint`, `HookOutcome`, `ConfiguredHook`,
  approval `by`) reach external plugin authors; `hooks` is a
  new crate to publish; config grows a strict handler schema,
  per-handler state, and a privilege boundary that docs must state plainly.
