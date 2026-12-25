#!/bin/sh
# Installs a Servo release binary on macOS or Linux.
#
#   curl -fsSL https://getservo.dev/install.sh | sh
#   curl -fsSL https://getservo.dev/install.sh | sh -s -- --version 0.13.0 --dir ~/bin
#
# It downloads one archive and its checksum from GitHub, checks the archive, and
# puts `servo` in ~/.local/bin or the folder given. It never uses sudo and changes
# no other file. Everything is in functions that the last line starts, so a
# download that is cut off runs nothing.

set -eu

RELEASES=https://github.com/brandonburrus/servo/releases

say() {
  printf '%s\n' "$*"
}

fail() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'USAGE'
Usage: install.sh [--version <version>] [--dir <folder>]

  --version <version>  Install this release. The default is the newest stable one
  --dir <folder>       Install into this folder. The default is ~/.local/bin
  --help               Show this help
USAGE
}

bad_usage() {
  printf 'error: %s\n\n' "$*" >&2
  usage >&2
  exit 2
}

fetch() {
  curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --connect-timeout 30 --retry 3 --output "$2" "$1"
}

# The release target for this computer.
find_target() {
  os="$(uname -s)"
  arch="$(uname -m)"
  # A shell under Rosetta reports the Intel processor it is given.
  if [ "$os" = Darwin ] && [ "$arch" = x86_64 ] &&
    [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
    arch=arm64
  fi
  case "$arch" in
    arm64 | aarch64) arch=aarch64 ;;
    x86_64 | amd64) arch=x86_64 ;;
    *) os=unknown ;;
  esac
  case "$os" in
    Darwin) say "$arch-apple-darwin" ;;
    Linux) say "$arch-unknown-linux-musl" ;;
    *) fail "there is no Servo binary for $(uname -s) on $(uname -m)" ;;
  esac
}

# The newest stable release, from the address that `releases/latest` leads to.
find_latest() {
  url="$(curl --fail --silent --show-error --head --proto '=https' --connect-timeout 30 \
    --retry 3 --output /dev/null --write-out '%{redirect_url}' "$RELEASES/latest")" ||
    fail "could not ask GitHub for the newest release"
  case "$url" in
    */releases/tag/v*) say "${url##*/v}" ;;
    *) fail "GitHub did not name the newest release" ;;
  esac
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum <"$1"
  else
    shasum -a 256 <"$1"
  fi | awk '{ print $1 }'
}

# The folder with every link in it resolved.
physical() {
  (cd -P -- "$1" 2>/dev/null && pwd -P)
}

# A path as a person would write it, with a `~` that is only printed.
# shellcheck disable=SC2088
short() {
  case "$1" in
    "$HOME"/*) printf '~/%s\n' "${1#"$HOME"/}" ;;
    *) say "$1" ;;
  esac
}

# shellcheck disable=SC2088
explain_path() {
  say
  say "$(short "$1") is not on your PATH. Add it with this line:"
  say
  case "${SHELL##*/}" in
    fish)
      say "  fish_add_path \"$1\""
      ;;
    zsh)
      say "  echo 'export PATH=\"$1:\$PATH\"' >> ~/.zshrc"
      ;;
    bash)
      profile='~/.bashrc'
      if [ "$(uname -s)" = Darwin ]; then
        profile='~/.bash_profile'
      fi
      say "  echo 'export PATH=\"$1:\$PATH\"' >> $profile"
      ;;
    *)
      say "  export PATH=\"$1:\$PATH\""
      ;;
  esac
  say
  say "Then open a new terminal."
  say
}

main() {
  version=''
  dir=''
  while [ $# -gt 0 ]; do
    case "$1" in
      --version | --dir)
        [ $# -ge 2 ] && [ -n "$2" ] || bad_usage "$1 needs a value"
        if [ "$1" = --version ]; then version="${2#v}"; else dir="$2"; fi
        shift 2
        ;;
      --help | -h)
        usage
        exit 0
        ;;
      *) bad_usage "unknown argument: $1" ;;
    esac
  done

  [ -n "${HOME:-}" ] || fail "HOME is not set"
  SHELL="${SHELL:-}"
  command -v curl >/dev/null 2>&1 || fail "curl is needed to download Servo"
  command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 ||
    fail "sha256sum or shasum is needed to check the download"

  target="$(find_target)" || exit 1
  if [ -z "$version" ]; then
    version="$(find_latest)" || exit 1
  fi
  printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$' ||
    fail "$version is not a Servo version"

  dir="${dir:-$HOME/.local/bin}"
  # The folder is made only once there is something to put in it.
  if grep -q '^"servo-agent ' "$dir/../.crates.toml" 2>/dev/null; then
    fail "Cargo installed the servo in $(short "$dir"). Run cargo uninstall servo-agent first, or choose another folder with --dir"
  fi
  [ ! -d "$dir/servo" ] || fail "$(short "$dir")/servo is a folder"

  scratch=''
  new=''
  trap 'rm -rf -- ${scratch:+"$scratch"} ${new:+"$new"}' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM HUP
  scratch="$(mktemp -d)" || fail "could not make a temporary folder"

  archive="servo-$version-$target.tar.gz"
  say "Downloading servo $version for $target"
  for file in SHA256SUMS "$archive"; do
    status=0
    fetch "$RELEASES/download/v$version/$file" "$scratch/$file" || status=$?
    if [ "$status" -eq 22 ]; then
      fail "there is no binary of servo $version for $target. With Rust installed, build it with: cargo install servo-agent --version $version --locked"
    elif [ "$status" -ne 0 ]; then
      fail "could not download $file"
    fi
  done

  expected="$(awk -v name="$archive" '$2 == name { print $1 }' "$scratch/SHA256SUMS")"
  if [ -z "$expected" ] || [ "$(sha256 "$scratch/$archive")" != "$expected" ]; then
    fail "the download does not match the release's checksum, so nothing was installed"
  fi

  mkdir -p -- "$dir" || fail "could not make the folder $dir"
  dir="$(physical "$dir")" || fail "could not open the folder"
  # In the same folder, so that the last step is a rename.
  new="$(mktemp "$dir/.servo.XXXXXX" 2>/dev/null)" ||
    fail "cannot write to $(short "$dir"). Choose another folder with --dir"
  tar -xzOf "$scratch/$archive" servo >"$new" || fail "could not unpack $archive"
  chmod 755 "$new"
  printed="$("$new" --version </dev/null 2>/dev/null)" || fail "the new servo does not start on this computer"
  [ "$printed" = "$version ($target)" ] || fail "the new servo reports the wrong version: $printed"
  mv -f -- "$new" "$dir/servo"
  new=''

  case ":$PATH:" in
    *":$dir:"*) ;;
    *) explain_path "$dir" ;;
  esac
  first="$(command -v servo || true)"
  if [ -n "$first" ] && [ "$(physical "$(dirname "$first")")" != "$dir" ]; then
    say "Another servo comes first on your PATH: $(short "$first")"
  fi
  say "Installed servo $version to $(short "$dir/servo"). Run servo to start."
}

main "$@"
