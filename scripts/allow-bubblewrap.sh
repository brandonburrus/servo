#!/usr/bin/env bash
# Install bubblewrap on a runner of GitHub's, and let it make a sandbox. Ubuntu 24.04 lets
# only programs with an AppArmor profile do so, and has none for bubblewrap.

set -euo pipefail

works() {
  bwrap --unshare-user --unshare-pid --ro-bind / / --proc /proc true
}

if ! command -v bwrap >/dev/null; then
  sudo apt-get update -qq
  sudo apt-get install -y -qq bubblewrap
fi
if ! works 2>/dev/null; then
  sudo tee /etc/apparmor.d/bwrap >/dev/null <<'PROFILE'
abi <abi/4.0>,
include <tunables/global>
profile bwrap /usr/bin/bwrap flags=(unconfined) {
  userns,
}
PROFILE
  sudo apparmor_parser -r /etc/apparmor.d/bwrap
  works
fi
bwrap --version
