#!/usr/bin/env bash
# The run that the inputs of the workflow `Benchmark` or `Evals` ask for, from the root of the
# repository. KIND says which. What it is given goes on to `run`, such as --plan to only check
# the inputs.
set -euo pipefail

options=(--part "$PART" --total-usd "$TOTAL_USD" --month-share "$MONTH_SHARE")
if [ "$KIND" = benchmark ]; then
  options+=(--opencode-bin bin/opencode --terminal-bench terminal-bench)
else
  options+=(--image "$IMAGE")
  read -ra suites <<< "$SUITES"
  for suite in "${suites[@]}"; do options+=(--suite "$suite"); done
fi
read -ra tasks <<< "$TASKS"
# An empty input of a start by hand turns into its default, so there is a word for all.
if [ "$TASKS" != all ]; then
  for task in "${tasks[@]}"; do options+=(--task "$task"); done
fi
if [ -n "$REPEATS" ]; then options+=(--repeats "$REPEATS"); fi
# A checkout takes a shorter one for the ID of another kind of repository, and fails.
if [ -n "$BASE" ] && [[ ! "$BASE" =~ ^[0-9a-f]{64}$ ]]; then
  echo "error: base is the whole ID of a commit, 64 characters" >&2
  exit 2
fi
if [ -n "$BASE" ]; then options+=(--base-servo-bin bin/servo-base); fi
exec uv run --locked --project quality python -m servo_bench "$KIND" run --out out \
  --servo-bin bin/servo "${options[@]}" "$@"
