---
type: Architecture Decision Record
title: "ADR-0106: GitHub Copilot is asked through GitHub's own runtime"
description: "A copilot plugin runs the installed Copilot CLI and speaks JSON-RPC with it, because Copilot Fusion exists only there; the runtime holds a copy of the conversation, and Servo's transcript stays the one that counts."
tags: [spec, adr, providers, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0106: GitHub Copilot is asked through GitHub's own runtime

**Status**: Accepted
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Amends**: [ADR-0089](0089-provider-apis-are-built-into-core.md)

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
6. **The client is written by hand**, about 300 lines over the SDK's own dependencies.

## Alternatives Considered

### GitHub's Rust SDK
- **Pros**: it follows the protocol for us, with typed events.
- **Cons**: it is a preview, took 48 seconds to compile in a trial, and brings OpenSSL for the features
  that embed the runtime.
- **Why rejected**: the plugin uses a dozen methods. The protocol version is checked at start, so
  a change is a clear error.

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
- The user needs the Copilot CLI, at a version whose protocol the plugin speaks.

## Revisit When

- GitHub documents an endpoint for Fusion, or opens Copilot's API to other clients.
- The runtime can no longer replace its prompt or limit its tools.

## Related

[Tech spec: GitHub Copilot](../tech/copilot.md) · [Tech spec: Providers](../tech/providers.md) · [Roadmap: F185](../ROADMAP.md)
