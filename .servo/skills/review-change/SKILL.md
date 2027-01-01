---
name: review-change
description: This skill should be used to review a code change in Servo before its pull request is opened or called ready, whoever wrote it. It applies when the user says "review this", "code review", "review PR 123", "look for bugs in this branch", or "is this ready to merge", and when planning a change that crosses the sandbox, permissions, config scopes, the session log, or two processes. It should not be used for choosing and running checks (use verify-change) or for merging main (use sync-main).
---

## Purpose

Find the defects that formatting, clippy, and a green test suite let through. In Servo they are seldom wrong logic inside one module. They sit where two sound parts meet, and in the second place that should have changed too, so most of this review reads code that the diff does not show. The deliverable is a short list of findings, each with a path from an input to a wrong result, and the fixes for those that are certain.

## Rules

- **Review with fresh eyes.** Whoever wrote the change believes its assumptions. Give the review to a subagent that gets the diff's range, this skill, and what the change is for, but not your reasons for thinking it correct. Where there are no subagents, start again from the diff and not from memory.
- **A finding is a path, not a suspicion.** Name the input or the order of events, follow it through the real code, and say what goes wrong. If a guard elsewhere stops it, drop it. If one step is assumed, say which.
- **Look for the decision before you report it.** Search `spec/`, `spec/adr/`, the nearest `AGENTS.md`, the tests, and the comment above the line. What is recorded is not a finding, unless the change makes the record false or breaks a promise in [`spec/SECURITY.md`](../../../spec/SECURITY.md).
- **Leave out** naming, formatting, missing comments, and what a check already refuses. Long is not complex: a flat match of 200 lines is fine.
- **The repository is public.** If a security defect is also in a released version, tell the owner privately and stop. Do not write it in a commit, a pull request, a comment, the spec, or a test name before a release has the fix.
- **Finding nothing is a result.** Do not fill the list.

## Workflow

```text
- [ ] Read the change and what it is for
- [ ] List its seams
- [ ] Ask the questions that fit
- [ ] Try to refute each finding
- [ ] Fix, then report
```

### 1. Read the change

`git fetch origin main && git diff origin/main...HEAD`, and `git diff HEAD` for what is not committed. For a pull request, its base may be another branch. Read the spec section it implements and the `AGENTS.md` of each directory it touches. A change to prose only needs no review here.

### 2. List its seams

Write down, for this change:

- each program, file, folder, message, and setting it newly reads, writes, or starts, and **who else can write it**
- each check it adds or passes through, and **every way to the same effect**
- each field, flag, and stored record it adds, and **every place that sets, resets, copies, or reads its neighbors**
- each function whose behavior changed, and **its callers**

This list decides how deep the review goes. A small change with no seams needs a few minutes.

### 3. Ask the questions

Take those that fit the seams. `rg` for the siblings: the answer is usually in a file that the diff does not touch.

**A. Can a command of the model have made this?** Servo's own process runs outside the sandbox, often on files that commands write.

- A program found by name, a path that may be a link, a repository with its own config, a folder shared with a sandboxed script, a lock that someone else holds, a port or process number that was free a moment ago.
- What is checked must be what is opened. Open first and check that, never check a name and open the name again.
- The same holds for text: a project's file, a server's reply, and the model's output are data, whatever they say about themselves.

**B. Is there another way to the same effect?** A protection is as good as the path that lacks it.

- Try each mode, scope (owner, project, flag, `-c`, environment), surface, and kind of file. Does the check run on all of them, or only on the path the change had in mind?
- Does an owner-only setting pass through one that a project may set, such as a name that is looked up in a merged table?
- What the owner approves, what is hashed, what is loaded, and what runs must come from one value. A new field has to show up in all four.
- Compare after normalizing, once, with the function that the consumer uses: prefixes, aliases, case, links, forms of an address.
- A key for "already asked" or "already checked" must hold everything the answer depended on.
- What happens when the check cannot decide, runs out of budget, or its plugin is off? It must refuse or ask. It must not fall through.

**C. Is text cleaned in the right order?** Redact secrets before encoding. Clean text for a terminal after the last decoding, right before it is shown. Every sink needs both: terminal, `servo run`, log, trace, export, app.

**D. Is "I could not find out" taken for "no"?** Missing, unreadable, malformed, cut off, only the first page, timed out, and written by a newer version are different answers. None of them may end, delete, overwrite, or count as empty. Watch for `unwrap_or_default`, `.ok()`, `if let Ok`, and `_ =>` in front of a decision.

**E. What state does this leave behind?**

- For each new field, list the transitions: start, resume, reload, fork, switch, cancel, error, end. Which of them forget it? State that lives as long as a turn or a session belongs in one value that is replaced whole.
- Does one `Option`, `bool`, token, or file mean two things? Name the states in an enum.
- Is something referred to by its position, a number that is used again, or "the current one", across an `await`, a removal, or a restart? Give it an identity, and drop an answer that comes for something gone.
- A yes counts for what it was given under. What change has to end it?

**F. What if it stops here?** Put a crash, a dropped future, a second caller, and a slow peer between every two steps.

- Record the new fact before destroying the old evidence, and spend a one-time value only once its receiver has taken it.
- Does a refused or failed operation leave its first half done?
- Does the time limit cover the whole operation, reading its output included, and leave out the time a person takes to answer?
- Cleanup that lives only in `Drop` does not run after a kill.
- What grows while the session lives, or runs on every frame, tick, or tool call?

**G. Where is the other copy?** Search for code that does the same job for another situation, and for lists that name the same things.

- `start`, `resume`, and `reload`. Session, agent, and automation run. Terminal, `servo run`, `servo rpc`, web, editor, and app. The real load and `servo doctor`. macOS and Linux.
- Did the change reach all of them? If not, make them share the step instead of adding it twice.
- For lists that must agree, use one table for the check, the display, and the test, or destructure without `..` so that a new field does not compile until someone decides.
- A trait method with a default compiles where it is not answered. Name each real type that should answer it.
- Before accepting a helper, look for it [in the SDK](#helpers-that-exist).

**H. Which value was not tried?** Empty, one, huge, deeply nested, repeated, not UTF-8, wider than one cell, a tab, a zero width, an escape, a date in another year, a clock that jumped, and a file laid out as people write it, blank lines included. Look at each index, slice, `clamp`, subtraction, and recursion that such a value reaches.

**I. Who reads this in another version?** A new value on a wire or in the log needs its version raised (`EVENT_SCHEMA_VERSION`, the connection's `PROTOCOL`), and an older reader that says so instead of dropping it. A test that holds two parts together has to run when either one changes (`scripts/affected.py`).

**J. Would deleting it make anything worse?** A layer that only passes on, a trait with one implementation and no test double, a setting that nobody sets, a parser for text that was a value a moment earlier.

**Then read the tests.** Do they reach the state the way production does, or set it by hand? Would each fail without the change? Do they cover the second path from B and G, and the refusal as well as the success?

### 4. Try to refute each finding

Read every step again as if someone else had claimed it. Then prove what can be proved cheaply: a failing test for a bug, a scratch folder for what git or a shell does. Say which findings rest on reading alone.

### 5. Fix and report

If the change is yours to edit, fix what is certain on the same branch, each bug with a test that fails without the fix. Fix the cause where the same mistake can return: one shared path beats a second careful copy. Leave what changes a decision, a promise, or the interface to the owner. After fixes, review only the fixes, then run `verify-change`.

Report the worst first. For each finding give the place (`path:line`), what happens and when, why it matters, whether it was reproduced or only read, and whether it is fixed. Close with what you did not look at.

| Severity | Meaning |
|---|---|
| High | Breaks a promise in `spec/SECURITY.md`, loses work, crashes, or silently does the wrong thing on a usual path |
| Medium | The same with a narrower trigger, or a structure that will cause it at the next change |
| Low | Small effect, or a cleanup |

## Helpers that exist

Each replaces copies that had drifted, so a new hand-written version of one of these is a finding. `helpers` needs the SDK's feature of that name, and `front_matter` the feature `front-matter`.

| For | Use, from `servo_agent_plugin_sdk` |
|---|---|
| Writing a file whole, or reading one that may be missing | `helpers::files::{replace, Replace, read, read_text, read_json}`. `Ok(None)` means missing and nothing else |
| A file that must not be reached through a link | `open_unlinked`, `read_unlinked`, `helpers::files::open_pinned` |
| A lock on a file | `helpers::files::{lock, lock_file}`, which take a limit |
| Running a program outside the sandbox | `helpers::program::{find, command, run, run_async}`, with limits on time and output |
| Running git outside the sandbox | `helpers::git::HostGit` |
| Running a confined command to its end | `SessionCtx::run_to_end` |
| Process groups to stop after a crash | `helpers::groups` |
| Front matter | `helpers::front_matter` |
| The name of a secret, or the form of an address | `SecretName::parse`, `canonical_ip` |
| Showing text that Servo did not write | `display_safe`, `without_escapes` |
| What one plugin does for another | `Registry::service`, `HostContext::service` |
