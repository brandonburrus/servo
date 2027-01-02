#!/usr/bin/env bash
# Install the package of the Linux app, use the app from it, and remove it again. Then try its updater.
#
#   app/shell/test/package.sh <package> [--needs-its-rule]
#
# It changes the system that it runs on, so it is for a machine of its own, such as a runner of CI.
# With `--needs-its-rule` it fails where a program may make a sandbox without the package's AppArmor rule,
# since it would prove nothing about the rule there.

set -euo pipefail

package="$(realpath "$1")"
here="$(dirname "$0")"
root() { if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi; }

root apt-get install -y -qq --no-install-recommends bubblewrap desktop-file-utils
# The rule of scripts/allow-bubblewrap.sh would hide one that does not work.
if [ -f /etc/apparmor.d/bwrap ]; then
  root apparmor_parser --remove /etc/apparmor.d/bwrap
  root rm /etc/apparmor.d/bwrap
fi
if [ "${2:-}" = --needs-its-rule ] && bwrap --unshare-user --ro-bind / / true 2>/dev/null; then
  echo "bubblewrap works here without a rule" >&2
  exit 1
fi

root apt-get install -y -qq --no-install-recommends "$package"
desktop-file-validate /usr/share/applications/dev.getservo.app.desktop
python3 "$here/linux.py" installed

root apt-get purge -y -qq servo-agent-app
for left in /usr/bin/servo /usr/bin/servo-app /etc/apparmor.d/servo-app /usr/share/applications/dev.getservo.app.desktop; do
  if [ -e "$left" ]; then
    echo "$left is left" >&2
    exit 1
  fi
done
if root grep -qs '^servo-app ' /sys/kernel/security/apparmor/profiles; then
  echo "the rule is left" >&2
  exit 1
fi
echo "the package is gone, with its rule"

root python3 "$here/update.py"
