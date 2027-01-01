---
name: sync-main
description: This skill should be used when merging main into a Servo branch, resolving conflicts with main, or getting a branch ready for its pull request. It applies when the user says "merge main in", "pull latest changes", "resolve the conflicts", "PR has merge conflicts", "X has landed, update the branch", or "open a PR", because ADR numbers, roadmap IDs, and schema versions collide with main even when git reports no conflict. It should not be used for cutting a release (use release).
---

## Purpose

Bring a branch up to date with `main` without losing either side's work or shipping a duplicate number. `main` takes several features a day, so do this once before opening a pull request. After that, do it only when the pull request reports a conflict or needs something new from `main`: it can merge without the newest `main`, and each merge restarts its checks.

## Rules

- **Merge, never rebase a pushed branch.** Pull requests are squashed, so merge commits cost nothing, while a rebase needs a force-push and a new signature on every commit.
- **`main` keeps its numbers; the branch renumbers.** What is on `main` may already be cited elsewhere.
- **Regenerate generated text, never merge it by hand.** A hand-merged snapshot passes review and fails CI.
- **Never drop a side to end a conflict.** If two changes disagree about behavior, and the specs do not settle it, ask the owner.
- **A failed run on `main` comes first.** `main` tests what was merged together, so nothing else merges until its fix is in.

## Workflow

```text
- [ ] Merge without committing
- [ ] Resolve conflicts
- [ ] Recheck the numbers, conflict or not
- [ ] Verify, then commit
```

### 1. Merge without committing

Start from a clean tree: commit the branch's own work first.

```sh
git fetch origin main
git merge --no-commit --no-ff origin/main
```

Leaving it uncommitted lets the checks run on the result. `task verify:changed` understands a merge in progress and skips what only `main` changed.

### 2. Resolve conflicts

Read what each side meant (`git log --oneline HEAD..origin/main -- <file>`) before choosing lines.

| File | Resolution |
|---|---|
| `spec/log.md` | `task spec:log:move -- <what-changed>`. It moves the branch's entries to a file of their own in `spec/log/`, takes `main`'s side of the rest, and stages both. Run it even when git reports no conflict, if the branch added to this file |
| `spec/adr/index.md` | Take `main`'s side: `git checkout --theirs spec/adr/index.md`. The rows are gone, and the header of each ADR holds what they said |
| `spec/ROADMAP.md` | Take `main`'s side of the tables, which are gone. Merge the prose by hand |
| Config reference tables, `docs/public/config.json` | Take either side, then `task docs:config` |
| `protocol/` schema snapshots | Take either side, then `UPDATE_SCHEMA_SNAPSHOTS=1 cargo test -p servo-agent-protocol --features schema --test schema_snapshot` |
| `protocol/src/lib.rs`, `plugin-sdk/src/lib.rs`, `core/src/lib.rs` | A new module is `mod x; pub use x::*;`, and a new type of an existing module needs no line there |
| `Cargo.lock` | `git checkout --theirs Cargo.lock` (`main`'s, in a merge), then `cargo check --workspace` adds the branch's entries |
| `insta` snapshots | Resolve the code first, rerun the test, and review with `task snap` |
| A feature moved to `spec/roadmap/delivered/` | Keep the move, and carry over edits the other side made to the block in `open/` |

### 3. Recheck the numbers

Git merges two different files numbered `0081` without a word, so check even after a clean merge.

- **ADR number:** `ls spec/adr | cut -c1-4 | grep '^[0-9]' | uniq -d` must print nothing. `task spec:check` refuses a duplicate too. To renumber the branch's ADR, change the file name, `title`, heading, the **Amended by** header of each ADR it amends, and every `ADR-00NN` and link the branch added. Search the code comments too.
- **`F` and `S` IDs:** `task spec:check` names a duplicate. `task spec:roadmap` prints no free ones while a duplicate is left, so use the command under "Take an ID" in the `edit-spec` skill, which also gives ADR numbers. Fix the IDs in commit-bound text as well: specs, the log, code comments, and the pull request.
- **`EVENT_SCHEMA_VERSION`** (`protocol/src/event.rs`) **and `API_VERSION`** (`plugin-sdk/src/manifest.rs`): if both sides raised one, the branch takes the next value, and its tests, specs, and upgrade path say so.
- **`/help` height:** a slash command from each side can push rows off the 24-row terminal in `testing/e2e/tests/tui.rs`.

### 4. Verify and commit

1. Look for a break that git cannot see: a function one side changed and the other newly calls, or a rule one side added that the other's new code skips. `git diff origin/main` is the branch's work as it will be reviewed.
2. Run the checks from the `verify-change` skill while the merge is still uncommitted.
3. Commit as `Merge origin/main with <what it brought> into <the branch's work>`.
4. Push only if the user asked, or if the branch already has a pull request they asked to keep current.

### 5. For a pull request

Repeat step 3 right before opening it. Say in the description when the work is outside the Terminal MVP milestone.

## Gotchas

- **Commits are signed through 1Password.** "failed to fill whole buffer" or "agent returned an error" means it is locked. Ask the owner to unlock it and retry. Never turn signing off, and never abort the merge over it.
- **`--ours` and `--theirs` swap in a rebase.** The table above is for a merge.
