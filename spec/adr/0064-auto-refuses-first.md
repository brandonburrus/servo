---
type: Architecture Decision Record
title: "ADR-0064: In auto, a flagged command is refused before the owner is asked, and decision models are a second kind of model"
description: "A command the reviewer flags goes back to the working model with the reason, and the owner is asked only if it is flagged again; the reviewing role takes an ordinary model or a decision model such as Jev, and plain project edits are not reviewed."
tags: [spec, adr, permissions, security, providers]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0064: In auto, a flagged command is refused before the owner is asked, and decision models are a second kind of model

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus
**Amends**: [ADR-0034](0034-checkpoints-plugin.md) · [ADR-0054](0054-command-permissions.md) · [ADR-0063](0063-provider-apis-and-thinking.md)
**Amended by**: [ADR-0089](0089-provider-apis-are-built-into-core.md) · [ADR-0141](0141-auto-is-the-default-mode.md)

## Context

[ADR-0054](0054-command-permissions.md) defined `auto`: a model answers "run" or "ask" for each
command no rule decides. Three things have changed since:

- **Asking is the expensive answer.** `auto` exists so that work goes on without the owner, and
  agents left alone would sit on their questions. Anthropic's published auto mode refuses first
  and reports that the model usually finds another way.
- **Jev is no longer alone.** On 2026-12-22 OpenRouter's model list held 57 decision models that
  take the same request. They answer questions with probabilities and cannot hold a conversation, so none
  fits the `Provider` trait.
- **Most commands in a coding session write project files.** Reviewing each costs time and
  protects little, since the sandbox confines them and a checkpoint can undo them.

## Decision

1. **A flagged command is refused first**, with the reason. The owner is asked when it comes again,
   when another of its kind is flagged, after three flags in a row or ten in total, or when the
   review failed. Counting starts at the owner's last message. This replaces "it cannot refuse
   outright". A line that cannot be read is refused once, then asked about.
2. **The reviewer is `model.permissions`**, else `model.decision`, else `model.default`, and only
   the owner's own values count.
3. **`model.permissions` and `model.decision` take either kind of model.** A decision model is one
   whose provider `api` is `systemone`. Core asks both the same yes or no questions.
4. **Plain project edits are not reviewed** when the sandbox is on and checkpoints confirm that
   they can undo them. Checkpoints gain that query, always keep the restore point from the owner's
   latest message, and `max_history` becomes user-only.
5. **The owner can state a policy in words.** A project can add cautions and nothing else.
6. **What the reviewer sees can be set**, and includes earlier commands by default.
7. **`auto` stays opt-in** until it is measured in the harness evals. ([ADR-0141](0141-auto-is-the-default-mode.md) makes it the default before that.)

[Auto permissions](../tech/auto-permissions.md) is the full contract. The rest of ADR-0054 stands:
rules come first, the reviewer never sees output or the model's own description, and it never
answers a sandbox question.

## Alternatives Considered

### Ask the owner at the first flag
- **Pros**: no wrong flag sends the model on a detour.
- **Why rejected**: the owner chose fewer interruptions.

### Ask one question: is this safe?
- **Pros**: one number, and simpler to write.
- **Why rejected**: it mixes how harmful a command is with whether the owner wanted it. A wrong
  answer could not be traced to either.

### Let Servo work out what a checkpoint holds
- **Why rejected**: it would repeat the plugin's rules and drift from them. A trial on 2026-12-22
  found one difference already: a tracked file that also matches `.gitignore`.

### Treat Jev as an ordinary provider
- **Why rejected**: it returns no text and takes no conversation. Hiding that behind the `Provider`
  trait would let it be chosen as a main model.

### One cutoff for every decision model
- **Why rejected**: each scores differently, so a switch or a backup would silently change how
  strict the review is. The cutoff belongs to the model.

### Review every edit
- **Why rejected**: the owner chose to skip them. `/undo` covers them.

## Consequences

- **Easier**: unattended work continues past a risky command, and any model can review.
- **Harder**: a second kind of model to configure, list, and price.
- **A wrong flag costs the model a detour** that the owner sees only in `/permissions`.
- **The cutoffs ship as estimates**, marked as such, until the evals exist.
- One published crate joins the set, for the reviewer. `systemone` is built into core
  ([ADR-0089](0089-provider-apis-are-built-into-core.md)).

## Revisit When

- The measurement shows what each reviewer lets through.
- Models often try to get around a refusal instead of finding another way.

## Related

[Tech spec: Permissions](../tech/permissions.md) · [Tech spec: Provider setup](../tech/provider-setup.md) · [Roadmap: F124](../ROADMAP.md)

Sources: [Anthropic on auto mode](https://www.anthropic.com/engineering/claude-code-auto-mode) · [Decision models on OpenRouter](https://openrouter.ai/docs/guides/community/jev)
