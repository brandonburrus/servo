---
type: Architecture Decision Record
title: "ADR-0147: In auto-merge the model looks after the pull request, and Servo watches, guards, and merges"
description: The model pushes, answers, resolves, and runs checks again with commands that Servo carries out. Servo wakes it for what is new, keeps the guardrails, and merges as the owner chose.
tags: [spec, adr, plugins, security, github]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-29T00:00:00Z" }
---

# ADR-0147: In auto-merge the model looks after the pull request, and Servo watches, guards, and merges

**Status**: Accepted
**Date**: 2026-12-29
**Deciders**: @brandonburrus
**Supersedes**: [ADR-0122](0122-servo-pushes-and-merges-for-the-owner.md)
**Amends**: [ADR-0144](0144-servos-sign-in-can-write.md)

## Context

Under ADR-0122 the model only changed files. After each turn Servo pushed, resolved, replied, had GitHub update the branch, and judged whether the turn had
done anything. On its first real pull request that went wrong: the owner had the model push by itself, and Servo then said three times that it "made no commit", and left the
comments open. The model in turn didn't know that the branch was out of date, or what Servo had done with its commits. Each such case needed one more rule.

## Decision

This is [ADR-0146](0146-the-model-or-the-user-acts.md) for auto-merge: the model or the owner acts, and Servo tells the model what it needs to know.

1. **The model looks after the pull request.** It fixes, commits, merges the base branch, pushes, replies, resolves, and has a flaky check run again. Servo carries out what touches
   GitHub, by a command of the model's that works in every turn while auto-merge is on, the owner's turns included.
2. **Servo watches, and wakes the model for what is new**, once for each thing. It judges no turn. It compares what GitHub has with what it saw last, so it makes no difference who pushed, or how.
3. **Nothing happens to the model's work behind its back.** Servo pushes, resolves, and updates nothing by itself.
4. **The guardrails stay in the commands.** Only the followed pull request, only new commits on top, never forced; the owner is asked for something that looks like a secret; replies are made
   harmless. A change in `.github/` is pushed without a question, unlike before: it is on the owner to check what the model does in the pull request. The question to merge names it.
5. **Servo merges, and only the owner turns it on, chooses the settings, and says how it merges.** `auto` asks after all where the model resolved a person's comment, a push
   changed `.github/`, or something that looks like a secret reached GitHub without the question.
6. **`reply` is on by default**, so that nobody finds a comment resolved without a word. **A branch that is only out of date wakes the model** where the repository requires it to be up to date.
   **A failed check can be run again once** for each commit, for which Servo's GitHub App may write Actions.
7. **These parts of ADR-0122 stay**: a merge names one commit and one base branch; Git with a network runs in a repository of Servo's own, and commits cross over as bundles; comments
   reach the model only from people who can write to the repository and from installed apps, unless the owner hands one over.

## Alternatives Considered

- **Keep the steps after the turn, and mend them.** Every way in which the model or the owner does a step first would need a rule of its own.
- **Let the model run `git push` and `gh` in the sandbox.** Nothing to build, and the model knows them. It needs the login inside the sandbox, and then one convincing comment is enough for a merge.
- **Let the model merge too.** What it reads is written by others. The merge is the one step that can't be taken back.
- **Have GitHub update an outdated branch.** It costs no turn. The model's checkout is then behind without its knowledge, and its next push is refused.
- **Tell the model everything at once, when all checks are done.** One turn for each round. A slow check then holds up every fix, which is why it was changed before.

## Consequences

- A turn costs a little more, since the model runs the commands. An outdated branch costs a turn that it did not before.
- A changed workflow runs on GitHub before the owner has seen it, with the secrets that the repository gives to it.
- A model that forgets to push is woken once for it. After that the question to merge says that commits are missing.
- What the owner has the model commit in their own turn is no longer pushed by itself. They ask for it.
- The owner reads replies under their own name that they did not see before. They end with `Written by Servo`, and can be turned off.
- Whoever installed the GitHub App before has to agree to one more permission. Until then, a check can't be run again with that sign-in.
- As before, all of this rests on the sandbox. Someone who can write to the repository can still steer a fix.

## Related

[ADR-0146](0146-the-model-or-the-user-acts.md) · [Auto-merge](../tech/auto-merge.md) · [Signing in](../tech/github.md#signing-in)
