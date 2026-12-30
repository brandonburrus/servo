---
type: Technical Spec
title: Critic
description: "The planned critic: a read-only agent on a model from another company that looks for problems in a plan or a change when the owner asks."
tags: [spec, tech, agents, plugins]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Critic

**Status**: The owner approved the screens of the [mock](https://claude.ai/artifact/MBMRvSo7UbddHbSbo45PC4#critic) on 2026-12-30, not yet the text of the definition. Lowest priority (P5), and nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F218`) · **Builds on**: [Subagents](subagents.md)

A model rarely finds its own mistakes. One from another company makes different ones, so it is worth asking before a plan is followed or a change is pushed. Today the owner can do
that with an agent definition of their own. This ships one.

```
/critic [what to look at]
```

Without words it looks at the last plan or answer, and the changes of the session.

- **It is an agent**, with a definition named `critic` that is built in: `read_only`, no agents of its own, at most 20 requests, a limit that needs the `budgeting` plugin. A definition of the owner with that name wins.
- **Its model** is `agents.critic_model`. Only the owner's own config sets it, never a project's. Without one, the first use [asks](#which-model), and keeps the answer.
- **Only the owner starts it.** The definition is not in the list that the model reads, so it costs nothing until it is used, and `agent start --agent critic` is refused to the model.
- **It gets** the task in the owner's words, what to look at, and the project. It doesn't get the conversation, which would bring the same assumptions along.
- **Its answer** comes back as [every agent's result](subagents.md#results). The session's model checks each point and asks which to fix, with those it accepts ticked. Choices that start ticked are new for `ask-user`. It changes nothing before the answer. For a plan or an answer it says what it would change and asks in words. With nothing found it says that in a line.

## Which model

The first use lists the models of every other provider that is set up, grouped by company, with each provider's default model first. Under the list it names the company that would get the code. The session's own model comes last, because it tends to miss the same things. The last row sets up another provider.

When only one provider is set up, it says so and offers to set up another first, or to use the session's own model. Setting one up takes the steps of [`/provider add`](provider-setup.md#setup) and comes back to the list with the new models in it.

## Its instructions

The proposed text of the definition, all of it new:

```text
Look for what is wrong with this work before it is relied on. Read the code it touches.
Report only problems that would change what someone does next: what breaks, where, and how
to check it. Put what blocks the work first. If you find nothing that matters, say so in
one line. Don't praise, don't restate the work, and don't suggest style.
```

**It needs a sandbox** that enforces `read_only`, as every read-only agent does, so it works with the `macos` and `linux` executors. Elsewhere it is refused with the reason, unless the owner set `agents.allow_unenforced_read_only`.

**It changes a rule.** [Subagents](subagents.md) leaves built-in agents out, because they would steer how the owner works. This one does nothing until the owner calls it, and that line changes when this is built.

**Left out**: starting by itself after a plan or an edit, several critics at once, and a model that steps into a running turn.

**Tests**: several providers, one provider, a provider set up on the way and one given up, a configured model without a key, the owner's own `critic`, no changes to look at, an attempt to write.
