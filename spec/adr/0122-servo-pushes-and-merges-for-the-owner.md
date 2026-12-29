---
type: Architecture Decision Record
title: "ADR-0122: In auto-merge the model fixes, and Servo pushes and merges"
description: Servo itself writes to GitHub with the owner's gh and git logins, from a repository of its own, and merges only a commit that the owner's choice covers.
tags: [spec, adr, plugins, security, github]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# ADR-0122: In auto-merge the model fixes, and Servo pushes and merges

**Status**: Superseded by [ADR-0147](0147-the-model-looks-after-its-pull-request.md)
**Date**: 2026-12-27
**Deciders**: @brandonburrus
**Builds on**: [ADR-0099](0099-github-references-resolve-through-gh.md)
**Amends**: [ADR-0110](0110-servo-signs-in-to-github.md)
**Amended by**: [ADR-0144](0144-servos-sign-in-can-write.md)

## Context

The owner wants a pull request taken to its merge: failed checks, review comments, and conflicts fixed, and the merge done never, after a
question, or by itself. What has to be fixed is described by text that others write, and the model reads it. The same model must not be what decides
to merge. In the sandbox it could not anyway: `gh`'s login is not readable there, and there is no network by default.

## Decision

1. **The model only changes files and commits.** Servo watches GitHub, starts each fix, pushes, answers comments, opens, and merges.
   For a fix that was held while checks ran, the model says when to push, with `auto-merge push` (amended 2026-12-28 by the owner). Servo still does it, with the same safeguards.
2. **Only the owner turns it on, chooses what is fixed, and says how it merges**: `none`, `ask`, or `auto`. `auto` is a yes given in advance, for the pull requests
   chosen at that moment. It does not cover a person's comment that Servo resolved: there Servo asks.
3. **A merge names one commit and one base branch.** A yes covers those, and an update from the base branch whose files Servo has checked.
4. **Servo writes with the owner's `gh` and Git logins.** Its own sign-in stays read-only, and also reads checks, commit statuses, and logs.
5. **Git with a network runs in a repository of Servo's own.** Commits cross over as bundles that the sandbox writes and reads.
6. **Comments reach the model only from people who can write to the repository, and from installed apps**, unless the owner hands one over.

## Alternatives Considered

- **Let the model run `gh`.** Nothing to build. It needs the login inside the sandbox, and then one convincing comment is enough for a merge.
- **GitHub's own auto-merge.** It needs no Servo to be running. It merges whatever is pushed later, goes on after `Stop`, is not
  available in every repository, and knows nothing of what the owner was shown.
- **A sign-in that can write.** No `gh` needed. Servo would keep a token that can change the code of every repository it was chosen for.
- **Push from the project's repository with hooks turned off.** Git reads many more settings that name a program or change an address, and the
  session's commands can write part of that folder.
- **Let `auto` merge over any comment that Servo resolved.** It never waits. A person's concern would then be answered, resolved, and merged by the same model, before they have looked.
- **Everybody's comments.** On a public repository a stranger could then steer the model.

## Consequences

- All of this rests on the sandbox. Where there is none, the model could use the owner's logins by itself, and Servo says so.
- What the model commits leaves the machine without a look by the owner. Servo searches it for secrets, which finds known forms only, and checks on GitHub run code
  from it, often with secrets of their own.
- With `auto`, a pull request that a person commented on still ends in a question. Only the comments of apps are fixed and merged without one.
- Without `gh`, opening, answering, and merging are left to the owner, with a link.
- It works only while the session's process runs, and pauses after a restart.
- The project's `pre-push` hook does not run, and Git LFS files have to be pushed by the owner.
- Someone who can write to the repository can still steer a fix. The sandbox, the permissions, the question for `.github/`, and the owner's yes are what is left against that. With
  `auto` the last one is missing, which is the owner's choice.

## Related

[Auto-merge](../tech/auto-merge.md) · [GitHub references](../tech/github.md)
