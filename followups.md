# Landing order and second passes (kept across context compaction)

Branches to bring onto agents/bold-kirch-a80136, all from 64ae482d:
1. page patch (committed directly there by its agent), then re-run by the verifier aa350b76bda62cd28
2. docs: 2f38683f 1488a215 f12b7cdc (worktree-agent-a5a9eacf784efd989)
3. spec: 1007f357 (after 1), ab562298 only with tasks 11-12 (worktree-agent-a56d14273c186c016)
4. task 10, then slow-host tests, then tasks 11, 12

Spec second pass (agent a56d14273c186c016):
- `servo` takes no task on its command line. Two sentences (surfaces.md, "still sends a task given on the
  command line" and "The task of the command line is not a held line") must say it is a task an embedding
  program passes with FrontendStart::with_task. The second also changes with task 10's fix: the task is
  the work ahead of the first held line.
- After tasks 11-12: the four lines that become false, check the 17 planned sentences, mark slices delivered.
- Decline walks: quit 0 more, no_config 1 more, accept 2 more (3 in all).

Docs second pass (agent a5a9eacf784efd989):
- frontends.mdx: page counts only when the command asked nothing.
- core/src/config/schema.rs trust.deny_behavior row ("naming its keys"), then task docs:config.
- six places about typing while a command runs, after tasks 11-12; SlashCommand::cancellable comment.

Task 11 extra requirements:
- Every box and modal (owner question, force-stop, pickers, ask, page, keybinds) takes keys only after a
  frame showed it. A double Enter on a permission box must not answer the question behind it.
- PageUp/PageDown on an approval count as reading only once the box was seen.
- Esc or Ctrl+C during a non-cancellable held command must stop the next held line from going first.
- scripts/tui-bench.py `answer` docstring: the terminal is asked after the first frame.

IDs: ADR-0089, F168, S757-S765. Accepted: worktree ready p95 289 ms. Final bench on a quiet machine.
Leftovers to report: 45,000 empty dirs in scratchpad/drive, agent worktrees.

Usability review (agent ae2d90b7534817854), after task 10 lands, in its own worktree next to task 11:
- H1 view.rs/app.rs: unmarked trust question: say "Press Up or Down to choose, then Enter", drop the
  "Enter Confirm" hint until something is marked, choices dim for the first 500 ms.
- H2 app.rs give_back: returned TEXT needs a notice too (only commands have one).
- H3 owner asked: save queued lines (and draft) to history when a start fails or a decline quits.
- M2 the command notice should give the reason. M5 frontend.rs deliver: a released line must not clear
  startup warnings. M6a show that typing under the trust box is kept. L3 "Up brings it back" wording when
  text came back too.
Task 11 also: H4 a list opened by a released line starts unmarked, takes only arrows and Enter, uses
  Standing (typing j/k/space must never answer it). M6b typing during a released /compact is kept.
Sent to agent a801f761cbe939ff1: M1 hint, M3 Decline labels, L2 Loading the project; M4 is its FIX 1.
Not doing unless asked: L1 slow terminal label, L4 dock title, cancelling a queued line.
Landed: 5750668f page fix, docs c8200408 695d18a4 6603695c.
Known gap left by owner's narrow choice: removing the worktree the session is in (switch_to counts).
OWNER DECIDED H3: save QUEUED LINES to input history when a start fails or a decline quits, nothing sent.
  /quit and Ctrl+C on purpose still drop them. The half-typed draft was not part of the question: leave it.
  Needs spec + docs lines (docs tui.mdx and steering-and-questions.mdx say what exit does to them).

Page fix VERIFIED (aa350b76bda62cd28) at 6603695c.
Slow-host harness done (branch worktree-agent-aad944a8027820790): 903bd77f lands now (25 pass),
  6694a101 (32 fail until tasks 10-12) lands with task 11/12. Tables of which test covers which wait are
  in that agent's report; every test is in plugins/tui/src/frontend/slow/{actions,waits,late}.rs.
Task 11 MUST: run a command with spawn_blocking + Handle::block_on, not plain tokio::spawn. A woken task
  sits in the worker's LIFO slot, so a command that prints and then blocks its thread holds the loop.
  Waits the plan's table lacks: hear() in release, permission::refresh (after a turn, after a mode event),
  next.subscribe and next.permissions in switch.
E2e flake permissions::always_writes_an_entry_and_keeps_the_files_comments: helper press_until_gone in
  testing/e2e/tests/tui.rs types one Enter per drawn chunk; orig copy in scratchpad/flake/tui.rs.orig.
LANDED: f328be66 helper spaced by time (20/20, 35 e2e pass), and the harness 903bd77f (1447 tui tests pass).
LANDED review fixes 45906229..2cebdd1c (8 commits). Follow-ups from them:
- Docs second pass: trust.mdx:105 and configuration-and-trust.mdx:126 name the choice `Decline`; it is now
  `Decline and quit` or `Decline and open without its config`, and quitting prints one line naming
  `servo trust grant`. tui.mdx: Ctrl+P before the session is open warns. Waiting after leaving: stderr line
  after 1 s, Ctrl+C/SIGTERM/SIGHUP then exits 3.
- Spec second pass: surfaces.md termination signals (~317) lacks the wait after the terminal is given back,
  its notice, and that a further signal exits 3; ADR-0017:52 choice names (accepted ADR: amend by note);
  surfaces.md:290 (picker keys) already stale. ADR/config specs: load_prompt_config is gone.
- PR BREAKING notes: startup_question, ProjectConfigPolicy non_exhaustive, load_prompt_config removed.
- Task 11: leaving a LIVE session closes it before the terminal is given back and hears no signal in
  sessions.close, so a slow close looks like a hang; without_terminal has the same for a session that opened.
e2e flake a_child_of_a_no_config fixed (wait_until_idle); combined tree 6080 unit + 117 e2e x3 pass
TASK 10 LANDED: 3702935f..d9f07d02, plus terminal question on its own thread and test helper. 1483 tui, 155 e2e tui pass.
Slow-host commit 6694a101: 14 of 59 still fail, all tasks 11-12. Choices made on task 10's owner points:
 commands wait for closes (keep, off the loop after task 11); lines after the mode key wait (keep);
 a signal during the closes after leaving ends the process with 3, as in opening::see_out (task 11).
Spec second pass: surfaces.md ~295 "keys wait while the previous session closes" is false now.
ALWAYS run the whole `binary(tui)` e2e (1 min), not a filter.
Main moved to 6d192d04 (#162, specs mostly; only spec/DESIGN.md overlaps, merges clean). Merge it before the
  final checks (sync-main), not while agents work. ADR-0089 is ALSO used by local branch
  agents/wonderful-shaw-e1891d, and main has 0088, 0090, 0091: renumber ours to the next free (0092 or later).
New agent worktrees start from main: tell agents `git switch -c <name> agents/bold-kirch-a80136`, not ff-only.
RUNNING: task 11 = af82f95216399eaab, usability = a1a85897823ccc4b3 (hand-made worktrees at ed8bc541, locked),
  verifier of task 10 = a7ef4021734a22e0a.
TASK 10 REJECTED by verifier a7ef4021734a22e0a: `!deploy` queued while `!make` starts runs after make fails.
  Fixing: af792e388c0a47f44 (branch fix-queued-shell). Re-verify with verify4/p_shell.py. Task 11 warned.
USABILITY LANDED: edba0a63..1f593c5b (1516 tui, 156 e2e tui). Decided: Ctrl+C AT the trust question is the
  decline key, so it keeps queued lines. A terminal that closes counts as a failed start and keeps them too.
  Docs second pass: tui.mdx ~131 false ("dropped"); steering-and-questions.mdx 41, 43; trust.mdx 109-115 box;
  notices' wording. Spec: surfaces.md 275 and 290, DESIGN.md 1001 (wheel moves startup choices: false).
