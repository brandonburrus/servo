---
type: Architecture Decision Record
title: "ADR-0180: An accepted suggestion goes to a branch of its own"
description: What the owner accepts from reflection becomes a commit on a new branch beside the open checkout, unless they choose their last branch or the open files. Servo opens the pull request when asked.
tags: [spec, adr, plugins, github]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0180: An accepted suggestion goes to a branch of its own

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0124](0124-reflection-edits-memory-and-proposes-the-rest.md)

## Context

An accepted suggestion changed the files of the open checkout and left the commit to the owner. They are usually in the middle of something else there, and a line in `AGENTS.md` or a new workflow goes to the others through a pull request of its own. The owner asked for a new branch, "to make opening a PR easier".

## Decision

1. **A new branch is the default**, from the newest state of the default branch that this computer knows. The last branch and the open files can be chosen instead.
2. **The checkout is not touched.** The commit is made from git's objects with an index of its own.
3. **Servo opens the pull request only when the owner asks for it**, for one branch, or for each one that they accept.
4. **The commits are made again through GitHub's API**, and the branch is created there only when they come out as the same commits. Git keeps having no network in a project.
5. **Code writes the words** of the commit and the pull request from the suggestion. What the owner typed in a session is not in them.

## Alternatives Considered

- **Switch the checkout to the new branch.** Simple, and the change works at once. It takes the open files along, or refuses when they are in the way.
- **A worktree for the branch.** Nothing open changes either. It copies a whole project for one line, and somebody has to remove it.
- **`git push`.** No commit has to be made twice. A command of the model can write the repository's configuration, and git would run what it names with the owner's sign-in.
- **Have a model write the pull request.** Better words perhaps. It costs a request and could repeat what the owner said in private.

## Consequences

- An accepted change works only once its branch is merged, and the page says so. Who wants it at once chooses the open files.
- A commit that GitHub makes differently, such as a signed one, is not pushed. The owner pushes that branch.
- A merged change to a file that trust rests on is a change like any other that is pulled.

## Related

[Reflection](../tech/reflection.md#where-an-accepted-change-goes) · [GitHub](../tech/github.md)
