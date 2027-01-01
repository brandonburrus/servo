---
name: edit-spec
description: This skill should be used when changing anything under Servo's spec/ directory, including writing or amending an ADR, adding, finishing, or reprioritizing roadmap features and slices, drafting a topic spec, or fixing spec drift. It applies when the user says "write the spec", "add it to the roadmap", "mark it delivered", "record this decision", "approve it" about a design, or "fix the drift", and when a code change makes a line in the spec false. It should not be used for the public docs site (use docs-prose).
---

## Purpose

Change the spec so that every place stating a fact agrees, the IDs are free, and the owner has approved each interface change. The deliverable is a spec edit that passes `task spec:check`.

## Where a fact lives

State it once, in its owner, and link to it from the others.

| Fact | Owner |
|---|---|
| Outcomes and scope | `spec/PRD.md`, `spec/product/` |
| How something behaves, and its contract | The topic spec in `spec/tech/` |
| Why it was decided, and what was rejected | An ADR in `spec/adr/` |
| When it ships, and the evidence that it did | `spec/roadmap/open/` or `delivered/` |
| What changed, in a few lines | A new file in `spec/log/` |
| How the terminal looks | `spec/DESIGN.md` |

## Rules

- **The owner approves interface changes, not contracts.** What a person sees and does in the terminal, the Mac app, or the web app goes to them before it is written as settled, as a mock when the change is large. Commands, flags, config keys, wire types, events, and trait signatures need no review. Mark a design as planned until it is built.
- **An accepted ADR is immutable**, its **Status** and **Amended by** headers aside. A changed decision gets a new ADR that amends or supersedes the old one.
- **The topic spec describes the present.** Rewrite the stale sentence. Do not add "previously" or "now": the log and the ADR hold the history.
- **Do not read `spec/roadmap/delivered/` through.** It is evidence for finished work. Find an ID with `grep -rnE '\*\*F49\b' spec/roadmap`.

## Workflow

### Take an ID

ADR numbers and `F` and `S` IDs are sequential, and unmerged branches hold ones that `task spec:adrs` and `task spec:roadmap` cannot see. Print the highest of each across the latest branches, and take the next:

```sh
git fetch -q origin
for b in $(git for-each-ref --sort=-committerdate --count=20 --format='%(refname)' refs/heads refs/remotes/origin); do
  git ls-tree --name-only "$b" spec/adr/ | grep -oE '/[0-9]{4}'
  git grep -hoE '\*\*[FS][0-9]+' "$b" -- spec/roadmap
done | tr -d '/*' | sort -uV | awk '{ k = substr($0, 1, 1); if (k ~ /[0-9]/) k = "ADR"; top[k] = $0 } END { for (k in top) print k, top[k] }'
```

If a branch is ahead of `main`, look at what it adds (`git diff --stat origin/main...<branch> -- spec`). When it already designs the same feature, stop and ask the owner which branch the work belongs on.

### Add a feature or slice

1. Take its ID. A decision that rules out a real alternative also gets an ADR, and any change to a contract also edits its topic spec.
2. Add it to its epic's file in `spec/roadmap/open/`, copying the form of a neighbor. "How to read this" in `spec/ROADMAP.md` defines the markers, priorities, and what a slice must name.
3. If a milestone needs it, add it to **Requires** in `spec/roadmap/milestones.md`.
4. Run `task spec:roadmap`. It prints the tables of open features, milestones, and epics, and refuses what they cannot read. No file keeps them.

### Finish a feature

1. Check a slice only when this checkout holds its evidence: the code and a test.
2. When every slice is checked, check the feature and move its whole block to the same file name under `delivered/`. A partly finished feature stays whole in `open/`.
3. Turn "planned" into present tense in the topic spec, and in that spec's line in `spec/tech/index.md`.
4. Mark its ADR `Accepted` in its header.
5. Add a log entry, then run `task spec:check`.

### Write an ADR

1. Write one only for a decision that constrains later work and had a real alternative. Breaking an invariant in `AGENTS.md` always needs one.
2. Copy the shape of the newest ADR: front matter, **Status**, **Date**, **Deciders**, **Amends**, then Context, Decision, Alternatives Considered with why each was rejected, Consequences, and Related. Aim for one screen.
3. If it amends or supersedes another, add **Amended by** or **Superseded by** to that ADR's header. `task spec:adrs` prints the list of records from these headers; there is no index to edit.
4. Cite deliverables by `F` ID. Milestone numbers get reassigned.

### Draft a topic spec

Before it is final, have a subagent that did not write the draft check it against the code on `main`, and its security if it touches permissions, secrets, or the network. Drafts written from memory of the code have named things that do not exist.

### Finish every edit

1. Search `spec/` and `docs/content/latest/` for the old wording, name, or number, and fix what is now false.
2. Say what changed in a new file, `spec/log/<today>-<what-changed>.md`, and link to the owner of the fact. Two or three lines are enough. `spec/log/index.md` shows the form. Never add to `spec/log.md`: it is closed, because every branch edited it and conflicted with the others.
3. Run `task spec:check` until it passes.

## Gotchas

- **`task spec:check` sees duplicate IDs and ADR numbers only in this checkout.** Two open branches can each pass with the same number, and `main` fails once both are merged.
- **A roadmap line is limited to 1000 characters.** A slice that hits the limit is repeating its topic spec; link instead.
- **Milestone and feature IDs stay out of `docs/`**, and milestone numbers stay out of commit messages. They are internal sequencing.
