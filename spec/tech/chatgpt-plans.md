---
type: Technical Spec
title: ChatGPT plans
description: "The proposed sign-in with a ChatGPT plan: how OpenAI lets local tools use a person's plan, how it would fit Servo's providers, what the plan can't do, and what has to be settled first."
tags: [spec, tech, providers]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ChatGPT plans

**Status**: Proposed, nothing built. Nobody has contacted OpenAI, and no client was registered · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F219`) · **Builds on**: [Provider setup](provider-setup.md), [Provider APIs](provider-apis.md)

A person with a ChatGPT plan could use Servo without an API key. OpenAI offers this to tools that run on the person's computer, as
[Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source). OpenCode and Pi use it.

The facts here are from summaries of OpenAI's pages and from Pi 1.12.0's published code, read on 2026-12-30. The pages themselves could not be opened, so each has to be read in full before anything is built.

## Whether Servo may

**This is not settled.** OpenAI's pages name "open-source projects" and "personal projects that run locally". Paid or hosted apps apply through a form. No page that was found says what counts as open source.

| For | Against |
|---|---|
| Servo runs on the person's computer, is free, and its source is public | Most of Servo is under FSL-1.1-MIT, which is source-available and not an open-source license by the usual definition |
| Each version becomes MIT after two years, and the SDK is MIT today | OpenAI lists only OpenClaw, OpenCode, Pi, and T3 as open-source integrations |
| There is no approval step: a tool registers itself at the first sign-in | OpenAI can switch a tool off for breaking its terms, and people would lose their provider |

The ways forward, for the owner to choose:

1. **Ask OpenAI** whether FSL counts, in words that the owner approves.
2. **Go through Codex instead.** The [agents of another harness](#going-through-codex) use the person's plan with no license question.
3. **Publish the provider's plugin alone under MIT.** This helps only if OpenAI looks at the client and not at the whole program, so it needs the same question.

## How it works

1. `/provider add`, then **ChatGPT plan**. Servo opens OpenAI's page in the browser. It says that Servo wants to use the plan.
2. The browser comes back to `http://127.0.0.1:1455/auth/callback`, with PKCE and a `state`, as the [sign-in of an MCP server](mcp.md) does. Over SSH the owner pastes the address that the browser ended on, whose `state` is checked in the same way.
3. The first sign-in registers this installation: the client ID `dynamic_agent_client`, the name `Servo`, and a random ID for the computer that holds nothing about it. OpenAI answers with a client ID that is
   used from then on. There is no secret in the program.
4. The access token lasts an hour, and Servo renews it. Tokens go to the keychain under `chatgpt/`, a prefix that no config can name and no command can set, in the way that MCP logins do, with the same lock so that two sessions never renew at once.

The port is fixed at the first sign-in. The Codex program uses the same one, so a port in use names that as the likely reason.

```jsonc
"providers": { "chatgpt": { "preset": "chatgpt" } }
```

It is a preset of its own beside `openai`, as the two OpenCode presets are, so that a person can have both and always sees which one pays. Its API is `responses` at `https://api.openai.com/v1`.
`servo provider rm chatgpt` deletes the tokens, and says where in ChatGPT's settings the access itself is taken back.

## What is different from a key

| OpenAI's rule | In Servo |
|---|---|
| `store: false`, streaming, no `previous_response_id` | How Servo asks already |
| No `temperature`, `top_p`, `metadata`, or `user` | A config that sets one is refused when it is read, with the reason |
| Only `POST /v1/responses` | The list of models can't be asked for, so it comes from the [catalog](provider-setup.md), and setup says that the first message is the check |
| No other endpoint for files or decisions | Images and PDFs go in the message. Decision models are not available, so `auto` needs a reviewer that is an ordinary model, and the setup recommends a small one of the plan |
| Hosted tools are not supported | Servo uses none |
| The plan's limit is shared with ChatGPT and other tools | A used-up limit is the kind `quota`, with the time it comes back when OpenAI gives one, and is not retried. A [backup](provider-setup.md#backup-models) does not take over by itself |
| No price per request | `/cost` says `Covered by your plan` and still counts tokens. A cost limit can't hold, so a session with one is refused on this provider, and limits of requests and tokens work |
| Consent before work in the background | Asked once, before the first automation, detached run, or goal uses the plan |
| Free to use, under the tool's own name, tokens kept on the person's computer | True today. The name in the sign-in is `Servo`, with none of OpenAI's logos |

Whether `prompt_cache_key` is allowed was not found. Without it the cache works less well.

## Going through Codex

The person signs in to the `codex` program with their plan, and Servo starts it as an [agent](subagents.md) through the Agent Client Protocol. Servo never sees the sign-in. It works for single tasks and not as the
model of a session, and Codex's own permissions and sandbox apply. The mock for agents of other harnesses shows it.

## What else changes

Interactive sign-in to a provider is deferred in the [roadmap](../ROADMAP.md) and in [provider setup](provider-setup.md). Approving this lifts it for ChatGPT, and both lines change then.

## Left out

- **Using the login that Codex left on the computer.** It belongs to another program.
- **A Claude plan as a provider.** Anthropic [doesn't permit](https://code.claude.com/docs/en/legal-and-compliance) it. Running the person's own Claude Code is the way that remains.
- **Several ChatGPT accounts.**

## Tests

A stand-in for OpenAI's sign-in and API on this computer: the first and a later sign-in, denied, a wrong `state`, a port in use, a pasted address, a renewal by two sessions at once, access taken back, a used-up
limit with and without a time, a refused field, and no token in any log. A run on a real plan needs the owner and comes last.
