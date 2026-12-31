---
type: Technical Spec
title: Critic
description: "`/critic`, a read-only agent on a model from another company that looks for problems in a plan or a change when the owner asks."
tags: [spec, tech, agents, plugins]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Critic

**Status**: Built. The owner approved the screens of the [mock](https://claude.ai/artifact/MBMRvSo7UbddHbSbo45PC4#critic) and every text for the model on 2026-12-30. `agents.critic_model` is not released yet, so it works only under `experimental` · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F218`) · **Builds on**: [Subagents](subagents.md)

A model rarely finds its own mistakes. One from another company makes different ones, so it is worth asking before a plan is followed or a change is pushed. `/critic`
starts one that does. The `agents` plugin has it (`plugins/agents/src/critic.rs`).

```
/critic [what to look at]
```

Without words it looks at the last answer and the changes of the session. With neither, it says so and starts nothing.

- **It is an agent**, with a definition named `critic` that is built in: `read_only`, no agents of its own, at most 20 requests, a limit that needs the `budgeting` plugin. A definition of the owner with that name wins, and stays read-only and without agents. A project's definition with that name never takes its place, because a clone could then choose who gets the code.
- **Its model** is `agents.critic_model`. Only the owner's own config sets it, never a project's. A model in the owner's own definition comes before it. Without either, the first use [asks](#which-model), and saves the answer once the critic has started.
- **Only the owner starts it.** The definition is not in the list that the model reads, so it costs nothing until it is used, and `agent start --agent critic` is refused to the model.
- **It gets** what to look at, the owner's messages, the last answer, the changes of the session (the uncommitted ones where nothing recorded those), and the project. The answer and the changes come as text from elsewhere, marked as data, and known secrets are taken out. The session's model hears only what to look at (`ChildSpec::brief`). It doesn't get the conversation, which would bring the same assumptions along.
- **Its answer** comes back as [every agent's result](subagents.md#results). A note of Servo's asks the session's model to check each point and ask which to fix, with those it accepts ticked (`ask-user --selected`, and `--detail` for where each one is). It is told to change nothing before the answer, for a plan or an answer to say what it would change and ask in words, and with nothing found to say that in a line.

| What it gets | At most |
|---|---|
| The owner's messages | The newest 32 KiB, 8 KiB of each |
| The last answer | 32 KiB |
| The changes | 64 KiB of lines in up to 200 files. The others are named with their counts |

## Which model

The first use lists the models of every other provider that is set up, grouped by company, up to three of each: the owner's default model first, and then the newest. Servo doesn't know which model a provider would call its default. Under the list it names the company that would get the code. The session's own model comes last, because it tends to miss the same things. The last row sets up another provider.

When only one provider is set up, it says so and offers to set up another first, or to use the session's own model. Setting one up takes the steps of [`/provider add`](provider-setup.md#setup) and comes back to the list with the new models in it (`FrontendServices::add_provider`). While a turn runs, the new provider applies only after it, so the owner is told to run `/critic` again then. A surface that can't set one up refuses, and the Mac app is one.

## Its instructions

The text of the definition:

```text
Look for what is wrong with this work before it is relied on. Read the code it touches.
Report only problems that would change what someone does next: what breaks, where, and how
to check it. Put what blocks the work first. If you find nothing that matters, say so in
one line. Don't praise, don't restate the work, and don't suggest style.
```

**It needs a sandbox** that enforces `read_only`, as every read-only agent does, so it works with the `macos` and `linux` executors. Elsewhere it is refused with the reason, unless the owner set `agents.allow_unenforced_read_only`.

**It is the one built-in agent.** [Subagents](subagents.md#out-of-scope) leaves others out, because they would steer how the owner works. This one does nothing until the owner calls it.

**The log has what it was started for**, as [`command.ran`](protocols.md): the model, and by count what it reads.

**Left out**: starting by itself after a plan or an edit, several critics at once, and a model that steps into a running turn.

**Tests**: several providers, one provider, a provider set up on the way and one given up, a configured model without a key, the owner's own `critic`, no changes to look at, an attempt to write. They ran against scripted model servers, and no real model has been the critic yet.
