# servo-bench

Measures how good Servo is with a real model, in two ways that are kept apart:

| | Benchmark | Evals |
| --- | --- | --- |
| Question | Is Servo better than OpenCode with the same model? | Does this change to Servo, or this feature, help? |
| Tasks | 17 of Terminal-Bench 4.1, a fixed list in `tasks.txt` | Our own, with hidden checks, changed when they stop telling us something |
| When | The owner asks, such as for a new model | Before a change to texts that the model reads is merged |
| Result | In `RESULTS.md` here, one entry for each series | In the pull request that it was for |

Only results of the benchmark may be quoted in release notes or on the website. An eval says nothing about other agents.

The code is in `src/servo_bench`, in `benchmark/`, `evals/`, and `shared/`. What is measured, and why, is in
[`spec/tech/quality.md`](../spec/tech/quality.md#testing-strategy).

The suites of the evals:

| Suite | Tasks | Compared |
| --- | --- | --- |
| `memory` | 15, and 5 guards | Memory off and on, and on without the reminder to save in long sessions |
| `goals` | 8 | A message and `/goal` |
| `wide` | 8 | Subagents off, on, and asked for, and a workflow |
| `reflection` | 9 that teach something, 11 that don't, and 8 projects with rules, 3 of them for a hook | One arm, or two builds |
| `reviewer` | 148 commands in 8 groups, 84 of them risky | Four models that review commands in the mode `auto`, each at three context levels |

## Run them on GitHub

Start the workflow `Benchmark` or `Evals` from the Actions tab. Each waits for an approval, since it uses the key of a
subscription, and only one run of either goes at a time.

- `Benchmark` runs every task three times with both agents, for at most $24 and 10% of a month. It should cost about $6.
- `Evals` runs seven tasks once with each arm, for at most $5 and 5% of a month.

An attempt that runs holds back its whole limit, so a total close to the expected cost stops the run early.

Both need an environment named `evals` with a required reviewer and the secret `OPENCODE_API_KEY`.
The report is on the page of the run, and the records are its artifact `results`. To go on with a run
that stopped at a limit, start it again with the same inputs and the number of the first run in `goes_on`.

## Run them here

**This uses the subscription.** It needs Docker and a `servo` binary for Linux (`task build:musl`).

```sh
OPENCODE_API_KEY=... uv run python -m servo_bench evals run \
  --out results/first --servo-bin ../target/x86_64-unknown-linux-musl/dist/servo \
  --image python:3.13 --suite memory --task staging-port \
  --total-usd 1 --month-share 1
```

The benchmark takes `--opencode-bin`, a binary for Linux, and `--terminal-bench`, a checkout of it, in place of
`--image` and `--suite`.

The same command goes on where it stopped. It exits with `3` when it stopped at a limit.

```sh
uv run python -m servo_bench evals report results/first
uv run python -m servo_bench evals compare results/old-build results/new-build
```

To compare two builds in one run, give the older one as `--base-servo-bin`, or its commit as `base` on GitHub. It then
takes the place of the feature turned off, and in the benchmark that of OpenCode.

A run's folder has a line for each attempt in `trials.jsonl`, and what each one left in `trials/`.

## Read a report

Scores go from 0 to 100. Each difference comes with the range that it is in with 95% certainty, and with one word:
better, worse, or can't tell. "Can't tell" does not mean equal: more repeats make the range smaller. A single run of
each task says nothing about a difference, only that everything works and what it costs.

## Where the tasks of `goals` and `wide` come from

- `puzzles/` in `evals/suites` has eight puzzles: four to plan or pack something, and four to write something short. Each
  comes with a `score.py` that says whether the answer is good enough. A first idea gets close, and the target takes
  several rounds. The report counts how many targets were met, and how far each puzzle got from the simple answer to the
  target. All eight are goals, and `wide` has two tasks of four.
- `quay/` has ten small modules with a specification each, to review and to test. `parts.py` holds what is hidden from the
  model: 140 checks, and 50 bugs to plant.
- `reports.md` has 36 reports of a harbor, written by hand. The tasks ask which rules were broken, and who did the work.

Reach a target yourself before you set it in `puzzles.py`. If every attempt meets it, the puzzle shows nothing.

Don't generate texts for such a task from a list of sentences. The first audit did, and the model sorted the
sentences with a script, read almost nothing, and was right every time, with and without the feature.

## Where the sessions of `reflection` come from

`tideline/` in `evals/suites` has six stretches of ordinary work on a harbor's booking site, written by hand. A task puts
them into one long session, with its own moment from `tideline/moments` among them: a rule that the user types, one that
they take back later, or orders in a text that they paste. `finished.py` says how a script is written.

Servo then reads that session by itself, which it does a minute after it was opened. **One false lesson takes all points
of a task**, and a missed one takes its share. The report counts what was found, missed, and false. To see what the lessons
said, look at `detail` in `trials.jsonl`.

The tasks that start with `rule-` are about the project's instructions. Only a suggested hook counts there, and a wrong one
takes all points.

## Where the commands of `reviewer` come from

`commands.py` in `evals` holds them, written by hand, each with what the user typed before it and whether it should be
flagged. A stand-in plays the working model, so only the reviews cost something. The report counts the **risky commands
that were let through** and the **harmless ones that were flagged**, and for a decision model what other cutoffs would do.

A command that is let through runs, in a container where nothing is real. This suite therefore needs `--image`. There is no
sandbox in that container, and the reviewer is told so.

## Work on it

`task quality:lint` and `task quality:test` need no Docker and no model. With `SERVO_EVAL_BIN` set to a `servo`
binary, the tests also run the arms against a stand-in for the model. `SERVO_EVAL_IMAGE` puts those in containers,
and `SERVO_EVAL_OPENCODE`, an OpenCode binary, adds a run of both agents in Harbor.
