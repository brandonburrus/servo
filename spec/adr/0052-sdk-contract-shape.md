---
type: Architecture Decision Record
title: "ADR-0052: The SDK contract is extensible, owned, serializable, and narrowed"
description: "Open public types are non_exhaustive, plugin contract types are owned and serializable with async register and render, commands and hooks get a narrower session handle, event sequence and time travel together, and tool output carries structured annotations."
tags: [spec, adr, plugins, sdk, protocol]
status: stable
generated: { by: "claude-code/claude-sonnet-5-6", at: "2026-12-22T00:00:00Z" }
---

# ADR-0052: The SDK contract is extensible, owned, serializable, and narrowed

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0046](0046-typed-plugin-contract-and-host-only-sdk-surface.md) · [ADR-0048](0048-canonical-content-blocks-and-protocol-v3.md)

## Context

Four findings from the 2026-12-19 code review were partly fixed, and two smaller
ones sat beside them.

- `ARCH-1`: many public types can still break a plugin when they gain a field or
  variant.
- `ARCH-3`: some signatures cannot cross a process boundary, which an external
  plugin host needs.
- `ARCH-4`: hooks and commands get the full session handle, so calls the host
  refuses still type-check.
- `ARCH-13`: an event's sequence number and timestamp are two options that are
  only ever set together.
- `COR-26`: attached context files are recognised by the shape of tool output,
  which the output itself can forge.
- `COR-10`: a full-sync mode exists that nothing turns on.

v0.10.0 shipped `API_VERSION` 1 and log schema 1. The tree is past both and
unreleased, so these breaks need no further version bump if they ship together.

## Decision

### `ARCH-1`: open types are `#[non_exhaustive]`

Admin, manager, session, context, execution, hook, frontend, background,
secrets, pricing, attachment and log-error types with public fields are marked.
The convention is `new(required)` then `with_<field>(value)`.

### `ARCH-3`: owned, serializable contract types

```rust
pub struct Manifest {            // Clone, no longer Copy
    pub id: Cow<'static, str>,
    pub version: Cow<'static, str>,
    pub description: Cow<'static, str>,
    pub narrow: Cow<'static, [NarrowRule]>,
    // the other fields are unchanged
}
pub struct NarrowRule { pub key: Cow<'static, str>, /* check unchanged */ }
fn id(&self) -> &str;            // PromptContribution, StatusContribution
fn aliases(&self) -> Vec<&str>;  // SlashCommand
pub struct ContextEntry { pub role: Cow<'static, str>, /* rest unchanged */ }
```

`Manifest`, `NarrowRule`, `NarrowCheck`, `PluginPriority`, `CommandSpec`,
`ChildSpec`, `ContextInfo`, `ContextEntry` and `SessionSnapshot` derive
`Serialize` and `Deserialize`.

`register` and `render` are async, and one call replaces `render` and
`render_reporting`:

```rust
#[async_trait]
pub trait Plugin {
    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()>;
}
#[async_trait]
pub trait PromptContribution {
    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock>;
}
#[non_exhaustive] // serde
pub struct PromptBlock { pub text: String, pub instructions: Vec<InstructionSource> }
```

A reload report is data only. `/reload` reads live objects from the session's
surfaces instead:

```rust
#[non_exhaustive] // serde
pub struct ReloadReport {
    pub system_prompt_sha256: Sha256Hex,
    pub system_prompt_blob: BlobRef,
    pub plugins: Vec<PluginRef>,
    pub slash_commands: Vec<String>,
    pub warnings: Vec<String>,
}
```

A stream item carries the time it was queued as data, absent on a replayed
event:

```rust
// StreamItem: serde, tag = "type", snake_case
Event { event: Box<Event>, queued_at_unix_us: Option<u64> },
Lagged { dropped: u64 },
```

Plugin-to-host operations are typed data in `sdk/src/protocol/plugin_host.rs`.
No transport is designed here.

| Method | Params besides `session_id` | Result |
|---|---|---|
| `session.context` | none | `{context}` |
| `session.context_text` | `msg_ids` | `{text}` |
| `session.edit_context` | `edit` | `{}` |
| `session.warn` | `message` | `{}` |
| `ui.warn` | `message` | `{}` |
| `ui.submit` | `text` | `{}` |
| `ui.ask` | `question` | `{answer}` |
| `ui.pick` | `title`, `items` | `{index?}` |

`hook.call` params are `{session_id, point, event, view: SessionView}`.

### `ARCH-4`: a narrower handle for commands and hooks

`Invocation.session` and `SessionCtx::session` are `Arc<dyn SessionOps>`, and
`ask`, `send`, `steer` and `ephemeral_fork` move to `SessionDriver`.
`Spawned.session` stays a full handle, and so do slash commands: they act for the
person at the frontend, and `/undo` and `/worktree` need it.

### `ARCH-13`: sequence and timestamp travel together

```rust
#[non_exhaustive]
pub struct Stamp { pub seq: u64, pub ts: String }
pub struct Event { pub stamp: Option<Stamp>, pub payload: EventPayload }
```

`seq` and `ts` become methods. The JSON is unchanged.

### `COR-26`: persisted output annotations

```rust
pub struct OutputAnnotation { pub plugin: String, pub kind: String, pub data: Value }
// ToolAfterPatch gains `annotations` and `with_annotation`
// Message::Tool and tool.finished gain `annotations`, omitted when empty
```

```json
"annotations":[{"plugin":"context_files","kind":"attached","data":{"paths":["sub/AGENTS.md"]}}]
```

The host sets `plugin`, redacts the strings in `data`, and drops more than 16 KiB
per call with a warning. Providers never encode annotations. A session saved
before this change loads with none, so each context file may attach once more
after it is resumed.

### `COR-10`: the full-sync mode is deleted

No `session.full_sync` key is added, and the store syncs as it did by default.
On macOS the standard library's `File::sync_all` already flushes the drive
cache, so the mode added nothing there.

### Approved signature extensions

Building the above needed more signature changes than it names. The owner
approved these:

- Core's plugin-load functions (`PluginSet::load`, `load_in`, and the
  administration variants) and prompt-render functions (`prompt::render`,
  `render_with`) are async.
- `CurrentSession::handle`, `Dispatcher::start`, and `Session::set_session_handle`
  take or return the narrower `Arc<dyn SessionOps>`.
- `ContextInfo::summarizer_limit: Option<u64>` is a public field: compaction
  sizes the summarizer's input to that model's window.

### What stays as it is

The owner accepted these remainders on 2026-12-22 rather than add API for them.

- **`ARCH-14`.** The SDK `Transcript` supplies message text and the committed
  count. Tool call details, streaming partials, usage, and notices stay in the
  terminal's own blocks; moving them speeds nothing up. Revisit when a second
  rich frontend shows which fields it needs.
- **`PERF-9`.** Four slash commands still take a full snapshot, about 1 to 2 ms
  each at 10,000 messages. Revisit if a command on a hot path needs one.
- **`PERF-7` and `PERF-8`.** A round still copies the transcript into the view
  and into the request, and a resume folds twice. Sharing messages by `Arc`
  would break every custom context policy for a few milliseconds a turn.
  Revisit if `stream/turn_over_10k_rows` or `resume/10k_rows` would improve by
  at least 20%.

## Consequences

- Struct literals and exhaustive matches outside the SDK break, and `event.seq`
  and `event.ts` become calls.
- Every plugin adds `#[async_trait]` and `async` to `register` and `render`.
- Async `register` is the risky step: some CLI commands load plugins with no
  async runtime, and a config edit validates plugins inside a synchronous
  callback.
- Nothing here designs or builds a transport.

## Related

- [ADR-0050](0050-accepted-review-risks.md): findings left as they are.
- [ADR-0051](0051-stop-kind-and-plugin-cli-verbs.md): the stop kind and verb seam.
- [Plugin system](../tech/plugin-system.md) and [protocols](../tech/protocols.md).
