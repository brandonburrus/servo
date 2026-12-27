#!/bin/sh
# Stands in for `curl` under docs/public/install.sh. FAKE_RELEASE is a folder with
# the files of one release, FAKE_VERSION its version, and FAKE_LATEST the version
# that `releases/latest` leads to. A missing file fails as a 404 does.
set -eu

output=''
url=''
while [ $# -gt 0 ]; do
  case "$1" in
    --output)
      output="$2"
      shift
      ;;
    https://*) url="$1" ;;
  esac
  shift
done

base=https://github.com/brandonburrus/servo/releases
if [ -n "${FAKE_CURL_STATUS:-}" ]; then
  exit "$FAKE_CURL_STATUS"
fi
case "$url" in
  "$base/latest") printf '%s' "$base/tag/v$FAKE_LATEST" ;;
  "$base/download/v$FAKE_VERSION/"*)
    file="$FAKE_RELEASE/${url##*/}"
    [ -f "$file" ] || exit 22
    cat "$file" >"$output"
    ;;
  *) exit 22 ;;
esac
