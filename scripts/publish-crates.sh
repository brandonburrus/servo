#!/usr/bin/env bash
# Publish the crate set named by the workspace manifests, in dependency order.
# scripts/publish-plan.py derives the list and order from `cargo metadata`; the
# manifests are the source of truth (see ADR-0042).
#
# The release workflow runs this with `--ci` and a short-lived token, after another
# of its jobs ran it with `--preflight` on the same commit. Reruns are safe: a
# version already in the sparse index is skipped, and each new version is waited
# on before the next dependent crate is published. Every published crate is
# packaged before the first upload, and also checked from its package
# (scripts/check-packages.py) unless `--ci` is given, because the preflight did it.
# `--preflight 1/3` checks a third of the crates, so that three machines can share them.
#
# A crate that crates.io has never seen stops `--ci` and `--preflight`, because
# trusted publishing can only add a version to a crate that exists.

set -euo pipefail

ALLOW_DIRTY=0
LIST_ONLY=0
PREFLIGHT_ONLY=0
CI_RUN=0
PART=1/1
for argument in "$@"; do
  case "$argument" in
    [1-9]/[1-9]) PART="$argument" ;;
    --allow-dirty) ALLOW_DIRTY=1 ;;
    --list) LIST_ONLY=1 ;;
    --preflight) PREFLIGHT_ONLY=1 ;;
    --ci) CI_RUN=1 ;;
    *) echo "usage: publish-crates.sh [--allow-dirty] [--list | --preflight [PART/PARTS] | --ci]" >&2; exit 2 ;;
  esac
done

INDEX_URL="${CRATES_IO_INDEX_URL:-https://index.crates.io}"
INDEX_TIMEOUT="${CRATES_IO_INDEX_TIMEOUT:-180}"
INDEX_POLL="${CRATES_IO_INDEX_POLL:-5}"
# crates.io takes 30 new versions at once, and then one more each minute.
RATE_LIMIT_WAIT="${CRATES_IO_RATE_LIMIT_WAIT:-65}"

METADATA="$(cargo metadata --locked --no-deps --format-version 1)"

if ! PLAN="$(python3 scripts/publish-plan.py --list <<<"$METADATA")"; then
  echo "error: could not derive the published crate set from the workspace manifests" >&2
  exit 1
fi
if ! UNPUBLISHED_PLAN="$(python3 scripts/publish-plan.py --unpublished <<<"$METADATA")"; then
  echo "error: could not derive the unpublished crate set from the workspace manifests" >&2
  exit 1
fi

CRATES=()
while IFS= read -r crate; do
  if [ -n "$crate" ]; then
    CRATES+=("$crate")
  fi
done <<<"$PLAN"
if [ "${#CRATES[@]}" -eq 0 ]; then
  echo "error: the workspace manifests name no crates to publish" >&2
  exit 1
fi

if [ "$LIST_ONLY" -eq 1 ]; then
  echo "$PLAN"
  exit 0
fi

preflight=(cargo package --workspace --locked --no-verify)
publish_flags=(--locked)
if [ "$CI_RUN" -eq 1 ]; then
  publish_flags+=(--no-verify)
fi
if [ "$ALLOW_DIRTY" -eq 1 ]; then
  preflight+=(--allow-dirty)
  publish_flags+=(--allow-dirty)
fi
while IFS= read -r unpublished_crate; do
  if [ -n "$unpublished_crate" ]; then
    preflight+=(--exclude "$unpublished_crate")
  fi
done <<<"$UNPUBLISHED_PLAN"

package_version() {
  python3 -c '
import json
import sys

name = sys.argv[1]
data = json.load(sys.stdin)
print(next(package["version"] for package in data["packages"] if package["name"] == name))
' "$1" <<<"$METADATA"
}

index_path() {
  local name="$1"
  case "${#name}" in
    1) printf '1/%s' "$name" ;;
    2) printf '2/%s' "$name" ;;
    3) printf '3/%s/%s' "${name:0:1}" "$name" ;;
    *) printf '%s/%s/%s' "${name:0:2}" "${name:2:2}" "$name" ;;
  esac
}

INDEX_FILE="$(mktemp)"
PUBLISH_LOG="$(mktemp)"
trap 'rm -f "$INDEX_FILE" "$PUBLISH_LOG"' EXIT

# Sleep for at most the requested seconds, without passing the shared deadline.
sleep_bounded() {
  local seconds="$1" deadline="$2" remaining
  remaining=$((deadline - SECONDS))
  if [ "$remaining" -le 0 ]; then
    return 0
  fi
  if [ "$seconds" -gt "$remaining" ]; then
    seconds="$remaining"
  fi
  sleep "$seconds"
}

# Exit 0 when the exact version is listed, or any version when the one given is
# empty, 1 when it is absent, and anything else when the index could not be read. Every transfer and retry delay is
# bounded by the deadline, which is a SECONDS timestamp shared with the caller.
index_has() {
  local crate="$1" version="$2" deadline="$3" url status last_status remaining
  local attempt=0 max_retries=3 retry_delay=2 wanted="\"vers\":\"${version:+$version\"}"
  url="${INDEX_URL%/}/$(index_path "$crate")"
  while :; do
    remaining=$((deadline - SECONDS))
    if [ "$remaining" -le 0 ]; then
      echo "error: timed out reading the crates.io index at $url" >&2
      return 2
    fi
    last_status=""
    if status="$(curl --silent --show-error --location \
      --connect-timeout "$remaining" --max-time "$remaining" \
      --output "$INDEX_FILE" --write-out '%{http_code}' "$url")"; then
      last_status="$status"
      case "$status" in
        200)
          if grep -Fq "$wanted" "$INDEX_FILE"; then
            return 0
          fi
          return 1
          ;;
        404) return 1 ;;
        408|425|429|500|502|503|504) ;;
        *)
          echo "error: reading $url returned HTTP $status" >&2
          return 2
          ;;
      esac
    fi
    if [ "$attempt" -ge "$max_retries" ]; then
      if [ -n "$last_status" ]; then
        echo "error: reading $url returned HTTP $last_status" >&2
      else
        echo "error: could not read the crates.io index at $url" >&2
      fi
      return 2
    fi
    attempt=$((attempt + 1))
    sleep_bounded "$retry_delay" "$deadline"
  done
}

wait_for_index() {
  local crate="$1" version="$2" deadline status
  deadline=$((SECONDS + INDEX_TIMEOUT))
  while :; do
    if [ "$SECONDS" -ge "$deadline" ]; then
      echo "error: $crate $version did not appear in the index within ${INDEX_TIMEOUT}s" >&2
      return 1
    fi
    if index_has "$crate" "$version" "$deadline"; then
      echo "$crate $version is visible in the index"
      return 0
    else
      status=$?
    fi
    if [ "$status" -ne 1 ]; then
      return "$status"
    fi
    sleep_bounded "$INDEX_POLL" "$deadline"
  done
}

# Publish one crate, and wait when crates.io says that versions come too fast.
publish() {
  local crate="$1" attempt
  for attempt in 1 2 3 4 5; do
    if cargo publish "${publish_flags[@]}" -p "$crate" 2>&1 | tee "$PUBLISH_LOG"; then
      return 0
    fi
    if [ "$attempt" -eq 5 ] || ! grep -Eq '(status|code|got) 429|Too Many Requests' "$PUBLISH_LOG"; then
      return 1
    fi
    echo "crates.io limits how fast versions are published; waiting ${RATE_LIMIT_WAIT}s"
    sleep "$RATE_LIMIT_WAIT"
  done
}

if [ "$CI_RUN" -eq 1 ] || [ "$PREFLIGHT_ONLY" -eq 1 ]; then
  new_crates=()
  for crate in "${CRATES[@]}"; do
    if index_has "$crate" "" "$((SECONDS + INDEX_TIMEOUT))"; then
      continue
    else
      status=$?
    fi
    if [ "$status" -ne 1 ]; then
      exit "$status"
    fi
    new_crates+=("$crate")
  done
  if [ "${#new_crates[@]}" -gt 0 ]; then
    echo "error: crates.io has no crate named: ${new_crates[*]}" >&2
    echo "The owner has to publish a first version by hand and set up trusted publishing for it." >&2
    exit 1
  fi
fi

echo "packaging the published crates before upload"
"${preflight[@]}"
if [ "$CI_RUN" -eq 0 ]; then
  packaged=()
  for crate in "${CRATES[@]}"; do
    packaged+=("$crate@$(package_version "$crate")")
  done
  target="$(python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])' <<<"$METADATA")"
  python3 scripts/check-packages.py "$target/package" "$PART" "${packaged[@]}"
fi
if [ "$PREFLIGHT_ONLY" -eq 1 ]; then
  exit 0
fi

for crate in "${CRATES[@]}"; do
  version="$(package_version "$crate")"
  deadline=$((SECONDS + INDEX_TIMEOUT))
  if index_has "$crate" "$version" "$deadline"; then
    echo "$crate $version is already published; skipping"
    continue
  else
    status=$?
  fi
  if [ "$status" -ne 1 ]; then
    exit "$status"
  fi
  echo "publishing $crate $version"
  publish "$crate"
  wait_for_index "$crate" "$version"
done
