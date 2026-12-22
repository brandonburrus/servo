#!/usr/bin/env bash
# Publish the crate set named by the workspace manifests, in dependency order.
# scripts/publish-plan.py derives the list and order from `cargo metadata`; the
# manifests are the source of truth (see ADR-0041).
#
# The release skill runs this from a clean, synced main checkout using local
# cargo credentials (the cargo credential store or CARGO_REGISTRY_TOKEN). Reruns
# are safe: a version already in the sparse index is skipped, and each new
# version is waited on before the next dependent crate is published. Every
# published crate is packaged and verified before the first upload.

set -euo pipefail

ALLOW_DIRTY=0
LIST_ONLY=0
PREFLIGHT_ONLY=0
for argument in "$@"; do
  case "$argument" in
    --allow-dirty) ALLOW_DIRTY=1 ;;
    --list) LIST_ONLY=1 ;;
    --preflight) PREFLIGHT_ONLY=1 ;;
    *) echo "usage: publish-crates.sh [--allow-dirty] [--list] [--preflight]" >&2; exit 2 ;;
  esac
done

INDEX_URL="${CRATES_IO_INDEX_URL:-https://index.crates.io}"
INDEX_TIMEOUT="${CRATES_IO_INDEX_TIMEOUT:-180}"
INDEX_POLL="${CRATES_IO_INDEX_POLL:-5}"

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

preflight=(cargo package --workspace --locked)
if [ "$ALLOW_DIRTY" -eq 1 ]; then
  preflight+=(--allow-dirty)
fi
while IFS= read -r unpublished_crate; do
  if [ -n "$unpublished_crate" ]; then
    preflight+=(--exclude "$unpublished_crate")
  fi
done <<<"$UNPUBLISHED_PLAN"

echo "packaging and verifying the published crates before upload"
"${preflight[@]}"
if [ "$PREFLIGHT_ONLY" -eq 1 ]; then
  exit 0
fi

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
trap 'rm -f "$INDEX_FILE"' EXIT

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

# Exit 0 when the exact version is listed, 1 when it is absent, and anything
# else when the index could not be read. Every transfer and retry delay is
# bounded by the deadline, which is a SECONDS timestamp shared with the caller.
index_has() {
  local crate="$1" version="$2" deadline="$3" url status last_status remaining
  local attempt=0 max_retries=3 retry_delay=2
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
          if grep -Fq "\"vers\":\"${version}\"" "$INDEX_FILE"; then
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
  publish_flags=(--locked)
  if [ "$ALLOW_DIRTY" -eq 1 ]; then
    publish_flags+=(--allow-dirty)
  fi
  cargo publish "${publish_flags[@]}" -p "$crate"
  wait_for_index "$crate" "$version"
done
