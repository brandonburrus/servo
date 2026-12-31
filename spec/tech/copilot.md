---
type: Technical Spec
title: GitHub Copilot
description: "The copilot plugin: Copilot's models and Copilot Fusion through GitHub's own runtime, how a conversation is kept and rebuilt, what reaches Servo from each Fusion step, sign-in, cost, and failures."
tags: [spec, tech, providers, plugins]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# GitHub Copilot

**Status**: Built, and seen on a real account: all three Fusion tiers and [what they did not show](#testing) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F185`) · **Decision**: [ADR-0106](../adr/0106-github-copilot-through-its-own-runtime.md)

A Copilot subscription is a provider like any other: its models are in `/model`, and `fusion` is
one of them. The `copilot` plugin serves it through the Copilot CLI that the user installed.

```jsonc
"providers": { "copilot": { "preset": "copilot" } }
```

## The runtime

- **Which program.** `COPILOT_CLI_PATH`, an absolute path, else the first `copilot` in an absolute
  folder of `PATH` that no command of a session can write. No config key names it, so a project cannot choose what is run.
- **How it runs.** `copilot --server --stdio --no-auto-update`, started on the first use, in an
  empty folder of its own, and shared by every session of the process that uses the same sign-in.
  It ends when Servo does, a crash included, because it stops when its input closes. One that leaves a
  call unanswered for a minute, or a reply for 15, is let go of, and the next request starts another.
- **How Servo speaks to it.** Through GitHub's Rust SDK, `copilot-sdk`, over the program's input and
  output. Its features that start or embed a program are off, and its version is pinned.
- **Which version.** The program has to speak the protocol of that SDK version, which is 4. An older
  program is told to update, and a newer one says that Servo has to.
- **What it keeps.** Its files are in a private temporary folder that goes with it, so no copy of a
  conversation is left in `~/.copilot`.

### Signing in

The program uses the sign-in that `copilot login` left. An `api_key_env` or `api_key_secret` on the
entry is handed to it instead, in an environment variable and never on its command line. Of the
owner's environment the program gets only what it needs to run and to reach GitHub: the usual
variables of a login, the proxy and certificate ones, and those that start with `COPILOT_` or `XDG_`. The
sign-in is checked before the first message is recorded, and a program that is not signed in is
not kept, so signing in works without a restart. The preset has `signs_in`, so setup asks for no
key and the row says **Uses its own sign-in**.

### What is turned off

The runtime is an agent too, so each conversation is created with Servo's system prompt in place
of its own and with `bash` as the only tool. Its instructions files, skills, MCP servers,
memory, custom agents, and automatic compaction are off. A call of any other tool is the runtime's
own affair and never reaches Servo.

## A conversation

`encode` (version 1) writes the model, the effort, the prompt, the tools, and every turn as JSON.
This is what the log's body hash covers, and rebuilding it is deterministic. `headers`,
`extra_body`, and request knobs that the runtime has no field for are refused, not dropped.

Sending finds a **live conversation**: one with the same model, effort, prompt, and tools whose
every turn equals the start of the body, by a digest of each. What is left of the body is then
either the results of all the calls it waits for, with anything the user said meanwhile, or new
user messages.

- **When one matches**, only the rest is sent. The runtime keeps its prompt cache and the
  models' thinking.
- **When none does**, after a resume, a compaction, `context drop`, a fork, or a model switch, a new
  one is made and the earlier turns are imported, with their call IDs and images. Thinking is not.
- **A request without tools**, such as a title, makes a conversation that is deleted after it.
- At most 32 are kept, and the least recent goes first, also one that waits for a result. A reply that is cancelled, fails, or is
  dropped ends its conversation, because what it holds is no longer known.

A message sent while commands run is queued in the runtime before the results are handed over, so
the model reads both in one request. Results are passed whole: the runtime would otherwise write one
over 20 KB to a file that the model cannot open.

## Copilot Fusion

`fusion` is a model whose effort is its tier: `standard`, `high`, or `max`. With none set,
as for a title, it is `standard`. Any other level is refused.

| From the runtime | In Servo |
|---|---|
| The pattern chosen, with Copilot's own words for it | A `session.notice`: `Fusion is using Single: one solver will work on your request.` |
| The models planned for it | Another: `Fusion picked GPT-5.5`, or for more than one what each is for |
| Each step with its model | A line of thinking |
| Text of a step that is not the answer yet | Thinking |
| The answer the turn settled on | The reply, once |
| A command that any step wants to run | A `bash` call, under Servo's permissions |
| The models of the steps | `served.routed`, each once, which the turn's [closing row](../DESIGN.md) names |
| A model that answers because Fusion could not choose | A `session.notice`, and `served.model`, which warns, and no `served.routed` for the rest of the turn |
| The credits of every step | `usage.charged_nano_usd` |

The notices are told before the first step and are no part of the conversation. They are a plan: a repair may not be
needed, so what was used is on the closing row. Copilot does not promise its words for a pattern, so without them
the pattern is only named.

A turn that goes to one model streams as any other does. A step that reviews the work can ask for
a command without a message of its own, and Servo then gets one reply per command. Token counts are
those of the main conversation, so that the context meter stays right, while the charge covers
every step.

## Cost

Copilot states what a reply cost in billionths of an AI credit, and a credit is one US cent. The
plugin puts it on `usage.charged_nano_usd`, in billionths of a dollar, and every cost figure takes it
in place of a price ([ADR-0031](../adr/0031-price-from-config-then-catalog-and-price-the-cache.md)
still applies where it is absent). No catalog prices `fusion`, and a session with a cost
limit refuses a model without a price, so the config has to state one there, which can be zero. The
limit then stops after the reply that crosses it.

## Models

`models.list` gives the models the account can use, with their windows, efforts, and image input. One
that an organization disabled is left out. `fusion` is added when the list has none, because the list is
of models and Fusion is on every plan. The provider is called `Copilot`, `fusion` is `Fusion`, and `auto` is `Auto`.
The others have the catalog's name, and before that has one the name in Copilot's own list
([display names](config.md#display-names)).

`auto` leaves the choice of a model to Copilot, so what it chose is `served.routed` too, under `Auto`, and does not warn.

## Failure modes

| Failure | What happens |
|---|---|
| The CLI is not installed, or nobody is signed in | The turn is not recorded, and the message says what to run |
| The program stops | The reply fails with its last words, and is retried with a new program if it had said nothing |
| It says nothing for 15 minutes | The reply fails as a timeout, and the next request starts another program |
| The quota is used up | Kind `quota`, not retried |
| GitHub limits the account | Kind `rate_limit`, waiting as long as it asks |
| A plan or an organization forbids the model | A 403, not retried |
| The conversation is too long | Kind `context_length`, as with every provider |

## Testing

A stand-in for the runtime speaks the protocol in process, and
[an end-to-end scenario](../../testing/e2e/tests/copilot.rs) runs the shipped binary against one that is a
program. An ignored test in the plugin does the same with GitHub's own CLI and a model server on this
machine, which needs no account:

```sh
COPILOT_CLI_PATH=/path/to/copilot cargo test -p servo-agent-plugin-copilot -- --ignored
```

None of these can run Fusion, which exists only on GitHub's side. The owner asked a question on Fusion
Standard, High, and Max with a real account on 2026-12-26. Each was answered in one reply without a command, and High and
Max chose the Single pattern, as their logs say. On High the owner then had a turn run 8 commands: Single again, and
Copilot named the one model it used. They ran Standard and Max again and found both good on 2026-12-30.

A signed-in account has since shown the rest:

- Cascade and Critique finish a turn that runs commands with `bash` as the only tool, and the commands of the steps that review the
  work reach Servo.
- A turn goes through Fusion when it goes on from imported history alone.
- The credits Servo shows are the ones GitHub billed.
- `copilot login` is found through the keychain, and the list says what the account can use.
