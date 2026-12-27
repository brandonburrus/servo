---
type: Architecture Decision Record
title: "ADR-0106: GitHub Copilot is asked through GitHub's own runtime"
description: "A copilot plugin runs the installed Copilot CLI and speaks to it with GitHub's Rust SDK, because Copilot Fusion exists only there; the runtime holds a copy of the conversation, and Servo's transcript stays the one that counts."
tags: [spec, adr, providers, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0106: GitHub Copilot is asked through GitHub's own runtime

**Status**: Accepted
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0089](0089-provider-apis-are-built-into-core.md)
**Amended by**: [ADR-0118](0118-a-tools-parameters-keep-their-order.md)

## Context

The owner wants a Copilot subscription to work in Servo, with Copilot Fusion. Fusion takes a
turn through several steps (a draft, a judge, a critic, a repair) and picks the model of each.
That logic is in the runtime inside the `copilot` program, and GitHub documents no endpoint for
it. Copilot's web API is not documented for other clients either, and using it means
introducing yourself as one GitHub knows.

GitHub does document that runtime: `copilot --server --stdio` speaks JSON-RPC, and its SDKs are
clients of it. The runtime is an agent of its own. It keeps the conversation, runs its own
loop, and has tools, instructions, compaction, and permissions that Servo has too.

## Decision

1. **A `copilot` plugin serves `api: "copilot"` by running the installed Copilot CLI.** GitHub's
   program signs in, chooses models, and sends the requests. Servo never holds the sign-in and
   never presents itself as another client.
2. **The runtime is reduced to a model.** Its system prompt is replaced with Servo's, its only
   tool is Servo's `bash`, answered by Servo, and its own tools, instructions, skills, MCP
   servers, memory, and compaction are off. A command that any step of Fusion asks for goes
   through Servo's permissions and sandbox like every other.
3. **Servo's transcript stays the one that counts.** `encode` writes the whole conversation each
   time, deterministically, in a format of Servo's own. The plugin then either goes on with a
   live conversation whose every turn matches that body, or starts a new one and imports the
   history. Losing the runtime therefore loses no conversation.
4. **What is recorded is what Servo asked the runtime for.** The requests the runtime makes to
   each model are not in the log.
5. **A provider can state its price.** `usage.charged_nano_usd` is what the provider says it
   charged. Where it is present it is the cost, because no table can price a turn that several
   models took part in.
6. **GitHub's Rust SDK speaks the protocol, and Servo runs the program.** `copilot-sdk` is built
   without its default features: Servo finds the installed CLI, starts it, and gives the SDK its two
   pipes. The version is pinned exactly, because the SDK is a preview.
7. **Servo sorts JSON keys itself.** The SDK turns on `preserve_order` in `serde_json`, and Cargo
   gives one answer to the whole build, so objects no longer sort themselves. Bytes that are hashed,
   compared, or cached go through `servo_agent_sdk::json`, whichever way the feature is set.

## Alternatives Considered

### A client written by hand
- **Pros**: about 300 lines, no new dependency, and `serde_json` stays as it was.
- **Why rejected**: the owner chose GitHub's own client, which follows the protocol for us and has
  its types and events.

### The runtime inside Servo, with the SDK's default features
- **Pros**: nothing to install, and the runtime always has the version the SDK expects.
- **Cons**: the CLI is a download of 190 MB and a program of 258 MB, and the SDK adds a second copy of the
  runtime beside it. It brings OpenSSL and a download into the build. It cannot load the runtime in
  a static musl program, which is what Servo's planned Linux binaries are. Loaded that way, a crash of the
  runtime is a crash of Servo.
- **Why rejected for now**: every user of Servo would carry it, and few use Copilot.

### Copilot's web API
- **Why rejected**: it is undocumented for clients like Servo, and it has no Fusion.

### Giving the whole turn to the runtime
- **Why rejected**: its tools and permissions would replace Servo's, and the log would hold a
  summary of somebody else's session.

### Standing between the runtime and the models
- **Pros**: the runtime can hand its model requests to its client, so each could be recorded.
- **Why rejected for now**: it makes Servo carry Copilot's own traffic, sign-in headers included.

## Consequences

- **Easier**: every Copilot model and Fusion tier works with one sign-in, and a new pattern of
  Fusion needs no release of Servo.
- **Harder**: the provider is not a pure encoder. It holds a process and live conversations, and
  a stored request says what was asked of the runtime, not what each model read.
- A resume or a compaction costs the next request the prompt cache, and the thinking of earlier
  turns is not imported.
- The user needs the Copilot CLI, at a version whose protocol the SDK speaks.
- A new SDK version is a change to review by hand. Some of its typed answers are stricter than what the
  program sends, so the plugin reads those as plain JSON.
- The SDK sets no limit on how long a call takes, so the plugin does.
- The SDK adds 5 MB to the 66 MB program, and about two minutes to a clean release build on four cores.

## Revisit When

- GitHub documents an endpoint for Fusion, or opens Copilot's API to other clients.
- The SDK leaves preview, or embedding the runtime gets small enough to ship.
- The runtime can no longer replace its prompt or limit its tools.

## Related

[Tech spec: GitHub Copilot](../tech/copilot.md) · [Tech spec: Providers](../tech/providers.md) · [Roadmap: F185](../ROADMAP.md)
