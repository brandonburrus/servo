# servo-bench

Measures how good Servo is with a real model. It answers three questions:

- Is Servo better than OpenCode, with the same model?
- Do memory, goals, subagents, and workflows help, compared with the same work without them?
- Did a change to Servo make it better or worse?

What is measured, and why, is in [`spec/tech/quality.md`](../../spec/tech/quality.md#testing-strategy).

| Suite | Tasks | Compared |
| --- | --- | --- |
| `public` | 17 of Terminal-Bench 4.1, listed in `tasks.txt` | OpenCode and Servo |
| `memory` | 15, and 5 guards | Memory off and on, and on without the reminder to save in long sessions |
| `goals` | 8 | A message and `/goal` |
| `wide` | 8 | Subagents off, on, and asked for, and a workflow |

## Run it on GitHub

Start the workflow `Evals` from the Actions tab. It waits for an approval, since it uses the key of a subscription. Its
defaults are the pilot: one run of nine tasks with each arm, for at most $5 and 5% of a month.

It needs an environment named `evals` with a required reviewer and the secret `OPENCODE_API_KEY`.
The report is on the page of the run, and the records are its artifact `results`. To go on with a run
that stopped at a limit, start it again with the same inputs and the number of the first run in `goes_on`.

## Run it here

**This uses the subscription.** It needs Docker, a `servo` binary for Linux (`task build:musl`), and for the suite
`public` an OpenCode binary for Linux and a checkout of Terminal-Bench.

```sh
OPENCODE_API_KEY=... uv run python -m servo_bench run \
  --out results/first --servo-bin ../../target/x86_64-unknown-linux-musl/dist/servo \
  --image python:3.13 --suite memory --task staging-port \
  --total-usd 1 --month-share 1
```

The same command goes on where it stopped. It exits with `3` when it stopped at a limit.

```sh
uv run python -m servo_bench report results/first
uv run python -m servo_bench compare results/old-build results/new-build
```

To compare two builds in one run, give the older one as `--base-servo-bin`, or its commit as `base` on GitHub. It then
takes the place of OpenCode, and of the feature turned off.

A run's folder has a line for each attempt in `trials.jsonl`, and what each one left in `trials/`.

## Read a report

Scores go from 0 to 100. Each difference comes with the range that it is in with 95% certainty, and with one word:
better, worse, or can't tell. "Can't tell" does not mean equal: more repeats make the range smaller. A single run of
each task says nothing about a difference, only that everything works and what it costs.

## Where the tasks of `goals` and `wide` come from

- `quay/` in `features/suites` has ten small modules with a specification each. The tasks have them written, fixed,
  reviewed, or tested. `parts.py` holds what is hidden from the model: 140 checks, and 50 bugs to plant.
- `reports.md` has 36 reports of a harbor, written by hand. The tasks ask which rules were broken, and who did the work.

Don't generate texts for such a task from a list of sentences. The first audit did, and the model sorted the
sentences with a script, read almost nothing, and was right every time, with and without the feature.

## Work on it

`task evals:lint` and `task evals:test` need no Docker and no model. With `SERVO_EVAL_BIN` set to a `servo`
binary, the tests also run the arms against a stand-in for the model. `SERVO_EVAL_IMAGE` puts those in containers,
and `SERVO_EVAL_OPENCODE`, an OpenCode binary, adds a run of both agents in Harbor.
