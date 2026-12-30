#!/bin/sh
# Installs a packed release archive of dist/ with the install script, and starts what it
# installed. The release workflow runs it for each archive that its runner can install.
#
# Usage: install-archive.sh VERSION TARGET
set -eu

version="$1"
target="$2"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

mkdir "$scratch/stand-ins" "$scratch/release"
ln -s "$PWD/scripts/tests/fake-curl.sh" "$scratch/stand-ins/curl"
cp "dist/servo-$version-$target.tar.gz" "$scratch/release/"
(cd "$scratch/release" && shasum -a 256 -- *.tar.gz > SHA256SUMS)
PATH="$scratch/stand-ins:$PATH" FAKE_RELEASE="$scratch/release" \
  FAKE_VERSION="$version" FAKE_LATEST="$version" \
  sh docs/public/install.sh --dir "$scratch/installed"
test "$("$scratch/installed/servo" --version)" = "$version ($target)"
