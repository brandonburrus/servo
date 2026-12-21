# servo-bench

The eval harness that answers one question: **does a change to Servo make it
better or worse on real work?**

It runs the `servo` binary against a fixed subset of Harbor tasks and records
success rate, tokens, wall time, and cost per task so runs are comparable over
time. The [roadmap](../../spec/ROADMAP.md#milestones) tracks the benchmark gate;
the [PRD](../../spec/PRD.md#success-metrics) defines the targets. The mechanism,
subset rule, and baseline procedure are in
[`spec/tech/quality.md`](../../spec/tech/quality.md).

## Status

The harness is implemented: the Harbor installed-agent adapter installs the
musl `servo` binary in each task container, runs
`servo run --no-stream --json -`, and writes an atomic JSON report. The fixed
10-task subset and the three-task smoke subset are committed. The `Lint` CI job
runs the harness's ruff checks and unit tests through `task invariants`; the
`Invariants` job builds the musl binary and uploads it as the `servo-musl-x86_64`
artifact (and the release preflight builds it on pull requests). The weekly
`evals` workflow runs the three-task smoke subset on its schedule and on manual
dispatch. Recording the first live
10-task baseline is still `S173` and needs a frontier-model run; the compare
command, the guarded report comparison, and the unmeasured template are in
place for it.

## The subset

`tasks.txt` lists the fixed 10-task Terminal-Bench 2.0 subset, one task id per
line. The subset was sampled once with seed 62 from tasks with timeouts of at
most 1800 seconds, stratified by difficulty, and fixed before the first
baseline: a subset that moves between runs measures the subset, not the
harness. Changing it means starting a new baseline series and recording why in
the commit message. Blank lines and `#` comments are ignored.

```
fix-git
feal-linear-cryptanalysis
cancel-async-tasks
polyglot-rust-c
financial-document-processor
multi-source-data-merger
large-scale-text-editing
caffe-cifar-10
sanitize-git-repo
headless-terminal
```

## Running

```sh
task setup            # from the repo root: uv sync + toolchains
OPENAI_API_KEY=... task benchmark
```

`task benchmark` checks for `uv`, `cargo-zigbuild`, `OPENAI_API_KEY`, and a
running Docker daemon, then builds the musl binary and runs `task evals:run`.
`task evals:run` remains available and runs the same build-then-benchmark
sequence without those preconditions. The default model is
`openai/gpt-6.2-sol`; `SERVO_BIN`, `MODEL`, and `OUT` can be overridden.
Alternatively, from this directory:

```sh
OPENAI_API_KEY=... uv run python -m servo_bench run \
  --tasks tasks.txt \
  --servo-bin ../../target/x86_64-unknown-linux-musl/release/servo \
  --model openai/gpt-6.2-sol \
  --out results/latest.json
```

The command exits `0` when the report is written, even if individual tasks
fail or are infrastructure errors. It exits `2` for invalid configuration
(missing tasks file, empty or duplicate task IDs, missing binary, unknown model,
or missing credentials) and `1` for a Harbor or report-write failure. Set
`OPENAI_BASE_URL` or `OPENAI_API_BASE` to use a custom endpoint; an API key is
still required.

## Comparing runs

`task compare BASE=results/baseline.json CANDIDATE=results/latest.json` (or
the same `uv run python -m servo_bench compare --base ... --candidate ...`
command) reports per-task status, cost, and wall-time changes and fails with
exit code `1` on a regression: a lost pass, a new infrastructure error, a lower
pass rate, or per-task cost or wall time more than 20% above the baseline
(`--max-cost-increase` and `--max-wall-increase` override the thresholds). A
report that cannot be read, or does not match schema version 1, model, or task
set, exits `2`. The committed `results/baseline.template.json` is an
unmeasured template, not a recorded result: it carries no measurements and
`compare` refuses a template as either side. Use it to see the report shape,
then record a live 10-task run as the real baseline.

## Report

`results/latest.json` is schema version 1. It records the model, fixed pricing,
one entry per task in `tasks.txt` order, and totals:

- Per task: `status` (`pass`, `fail`, or `infra_error`), reward, input, cached,
  and output tokens, `cost_usd`, `wall_time_seconds`, and the first exception
  type and message, if any.
- Totals: listed, graded, passed, and failed task counts; infrastructure error
  count; `pass_rate`; token totals; `cost_usd`; and wall time.
- `pass_rate` is `passed / graded`, excluding infrastructure errors. When any
  infrastructure errors are excluded, `note` says so. A missing trial, an
  invalid or missing Harbor reward, or a Servo sidecar exit code of 2 or 3 is an
  infrastructure error with a `null` reward.
- Token usage comes from the `model.response` records in `servo.jsonl`, with
  Harbor's token totals as a fallback. Cost uses fixed rates of $2.00 per
  million input tokens, $0.10 per million cached input tokens, and $10.00 per
  million output tokens; `input_tokens` includes cached tokens.

Reports and Harbor job directories are written under `results/` and are
gitignored, except for the unmeasured `results/baseline.template.json` template
and `.gitkeep`; record a live baseline under its own tracked filename when the
first run happens.

## Development

```sh
task evals:fmt        # format and safe lint fixes
task evals:lint       # ruff check + format check
task evals:test       # unit tests; no Docker or model calls
```

The tests use Harbor's in-process types and fake trial results. They do not
build containers or call the model, so a live baseline remains a separate
owner-run step. `Lint` runs `task evals:lint` and `task evals:test` on every PR
and push through `task invariants`.
