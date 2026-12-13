# servo-bench

The eval harness that answers one question: **does a change to Servo make it
better or worse on real work?**

It runs the `servo` binary against a fixed subset of Harbor tasks and records
success rate, turns, tokens, wall time, and cost per task so runs are comparable
over time. The [roadmap](../../spec/ROADMAP.md#milestones) tracks the benchmark
gate; the [PRD](../../spec/PRD.md#success-metrics) defines the
targets. The mechanism, subset rule, and baseline procedure are in
[`spec/tech/quality.md`](../../spec/tech/quality.md).

## Status

Scaffold only. `task evals:run` currently exits non-zero because the adapter is
not written yet; nothing here has produced numbers, so no baseline exists.

## The subset

`tasks.txt` lists the task ids in the subset, one per line. It is intentionally
empty until the first baseline is taken, because the rule is *fix the subset
before the first run and never touch it again*: a subset that moves between runs
measures the subset, not the harness. Changing it means starting a new baseline
series and recording why in the commit message.

The subset is deliberately small and weighted toward multi-turn shell work,
since that is the only thing Servo's design changes.

## Running

```sh
task setup            # from the repo root: uv sync + toolchains
task evals:run        # builds the musl binary, then runs the subset
task evals:lint       # ruff check + format check
```

Results are written to `results/` and are gitignored; numbers worth keeping go
into a note next to the decision they justified, not into the repository as
artifacts.
