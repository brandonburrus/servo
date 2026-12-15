#!/usr/bin/env bash
# Publish the four ADR-0010 crates in dependency order.
#
# The release workflow supplies a short-lived crates.io token through
# CARGO_REGISTRY_TOKEN. Reruns are safe: a version already in the sparse index
# is skipped, and each new version is waited on before the next dependent crate
# is published.

set -euo pipefail

ALLOW_DIRTY=0
case "${1:-}" in
  --allow-dirty) ALLOW_DIRTY=1 ;;
  "") ;;
  *) echo "usage: publish-crates.sh [--allow-dirty]" >&2; exit 2 ;;
esac

CRATES=(
  servo-agent-sdk
  servo-agent-core
  servo-agent-tui
  servo-agent
)

INDEX_URL="${CRATES_IO_INDEX_URL:-https://index.crates.io}"
INDEX_TIMEOUT="${CRATES_IO_INDEX_TIMEOUT:-180}"
INDEX_POLL="${CRATES_IO_INDEX_POLL:-5}"

METADATA="$(cargo metadata --no-deps --format-version 1)"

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

# Exit 0 when the exact version is listed, 1 when it is absent, and anything
# else when the index could not be read.
index_has() {
  local crate="$1" version="$2" url status
  url="${INDEX_URL%/}/$(index_path "$crate")"
  if ! status="$(curl --silent --show-error --location \
    --retry 3 --retry-delay 2 \
    --output "$INDEX_FILE" --write-out '%{http_code}' "$url")"; then
    echo "error: could not read the crates.io index at $url" >&2
    return 2
  fi
  case "$status" in
    200) grep -Fq "\"vers\":\"${version}\"" "$INDEX_FILE" ;;
    404) return 1 ;;
    *)
      echo "error: reading $url returned HTTP $status" >&2
      return 2
      ;;
  esac
}

wait_for_index() {
  local crate="$1" version="$2" deadline status
  deadline=$((SECONDS + INDEX_TIMEOUT))
  while :; do
    if index_has "$crate" "$version"; then
      echo "$crate $version is visible in the index"
      return 0
    else
      status=$?
    fi
    if [ "$status" -ne 1 ]; then
      return "$status"
    fi
    if [ "$SECONDS" -ge "$deadline" ]; then
      echo "error: $crate $version did not appear in the index within ${INDEX_TIMEOUT}s" >&2
      return 1
    fi
    sleep "$INDEX_POLL"
  done
}

for crate in "${CRATES[@]}"; do
  version="$(package_version "$crate")"
  if index_has "$crate" "$version"; then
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
