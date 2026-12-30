#!/usr/bin/env bash
# The run that the inputs of the workflow `Evals` ask for, from the root of the repository.
# What it is given goes on to `servo_bench run`, such as --plan to only check the inputs.
set -euo pipefail

options=(--part "$PART" --total-usd "$TOTAL_USD" --month-share "$MONTH_SHARE")
read -ra suites <<< "$SUITES"
for suite in "${suites[@]}"; do options+=(--suite "$suite"); done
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
exec uv run --locked --project evals/benchmark python -m servo_bench run --out out \
  --servo-bin bin/servo --opencode-bin bin/opencode \
  --terminal-bench terminal-bench --image "$IMAGE" "${options[@]}" "$@"
