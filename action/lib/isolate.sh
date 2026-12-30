#!/bin/bash
# Runs one command on a Linux runner without root, away from the rest of the job.
#
#   sudo isolate.sh <plan file>
#
# The plan is a file of NUL-ended strings, which run.py writes and this deletes:
#
#   user id, group id, workspace, folder of Servo, folders to hide (a count, then each),
#   variables (a count, then each as NAME=value), then the command
#
# The command sees the runner's own files, so every tool that is installed works, but:
#
# - it has no root, no groups, and no way to gain either,
# - it sees no process that it did not start, so not the runner that holds the job's token,
# - it has no socket of Docker, systemd, or D-Bus,
# - what it writes outside the workspace and Servo's folder is thrown away when it ends.
#
# It shares the network with the job. Nothing outside the command changes: later steps have
# their `sudo` and Docker as before.

set -euo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin

fail() {
  printf 'error: could not separate Servo from the rest of the job: %s\n' "$*" >&2
  # No code of Servo's own, so that nobody takes it for an answer of Servo.
  exit 125
}

if [ "${1:-}" != --inside ]; then
  [ "$(id -u)" = 0 ] || fail "it needs root to take root away"
  plan="$(realpath -- "$1")"
  # Not under a folder that is layered below, which the kernel refuses.
  base="$(mktemp -d /servo-run.XXXXXXXX)"
  code=0
  # `--kill-child` ends everything in it when this script is killed.
  unshare --mount --pid --ipc --uts --fork --kill-child --propagation private \
    -- "$BASH" "$(realpath -- "$0")" --inside "$base" "$plan" || code=$?
  rm -rf --one-file-system -- "$base"
  exit "$code"
fi

base="$2"
mapfile -d '' -t plan <"$3"
rm -f -- "$3"

uid="${plan[0]}" gid="${plan[1]}" workspace="${plan[2]}" servo="${plan[3]}"
[ "$uid" != 0 ] || fail "the job runs as root"
at=4
hide=("${plan[@]:at+1:plan[at]}")
at=$((at + 1 + plan[at]))
variables=("${plan[@]:at+1:plan[at]}")
at=$((at + 1 + plan[at]))
command=("${plan[@]:at}")

root="$base/root"
mkdir "$base/root" "$base/layers" "$base/tmp" "$base/empty"
chmod 1777 "$base/tmp"
mount -t tmpfs -o mode=755 servo "$root"

for path in /* /.[!.]*; do
  name="${path#/}"
  if [ -L "$path" ]; then
    cp -P -- "$path" "$root/$name"
    continue
  fi
  [ -d "$path" ] || continue
  case "$name" in
    # Made below, or of no use to a command.
    dev | proc | run | sys | tmp | boot | lost+found | media | mnt | root | servo-run.*) continue ;;
  esac
  mkdir -p "$root/$name" "$base/layers/$name/upper" "$base/layers/$name/work"
  chown --reference="$path" "$base/layers/$name/upper"
  chmod --reference="$path" "$base/layers/$name/upper"
  mount -t overlay servo "$root/$name" \
    -o "lowerdir=/$name,upperdir=$base/layers/$name/upper,workdir=$base/layers/$name/work" ||
    fail "the files in /$name cannot be layered"
done

mkdir "$root/dev" "$root/proc" "$root/run" "$root/sys" "$root/tmp"
mount --bind "$base/tmp" "$root/tmp"
mount -t proc -o nosuid,nodev,noexec proc "$root/proc"
mount --rbind /sys "$root/sys"

mount -t tmpfs -o mode=755,nosuid servo "$root/dev"
for device in null zero full random urandom tty; do
  : >"$root/dev/$device"
  mount --bind "/dev/$device" "$root/dev/$device"
done
mkdir "$root/dev/pts" "$root/dev/shm"
mount -t devpts -o newinstance,ptmxmode=0666,mode=620,nosuid,noexec devpts "$root/dev/pts"
mount -t tmpfs -o mode=1777,nosuid,nodev servo "$root/dev/shm"
ln -s pts/ptmx "$root/dev/ptmx"
ln -s /proc/self/fd "$root/dev/fd"
ln -s /proc/self/fd/0 "$root/dev/stdin"
ln -s /proc/self/fd/1 "$root/dev/stdout"
ln -s /proc/self/fd/2 "$root/dev/stderr"

# Only what looks up names. Every socket of the runner is left out.
mount -t tmpfs -o mode=755,nosuid,nodev servo "$root/run"
mkdir -m 1777 "$root/run/lock"
if [ -d /run/systemd/resolve ]; then
  mkdir -p "$root/run/systemd/resolve"
  for file in resolv.conf stub-resolv.conf; do
    [ ! -f "/run/systemd/resolve/$file" ] || cp "/run/systemd/resolve/$file" "$root/run/systemd/resolve/"
  done
fi

# The folders of the runner hold its login, the job's event, the credentials of the
# checkout, and the files that pass values to later steps.
for path in "${hide[@]}"; do
  [ -d "$path" ] || continue
  mkdir -p "$root$path"
  mount --bind "$base/empty" "$root$path"
done
for path in "$workspace" "$servo"; do
  mkdir -p "$root$path"
  mount --bind "$path" "$root$path"
done

mkdir "$root/.old"
cd "$root"
pivot_root . .old
umount -l /.old
rmdir /.old
mount -o remount,bind,ro "$servo/bin" 2>/dev/null || {
  mount --bind "$servo/bin" "$servo/bin"
  mount -o remount,bind,ro "$servo/bin"
}
cd "$workspace"

# This shell stays as the first process, which ends what the command left running.
code=0
env -i "${variables[@]}" /usr/bin/setpriv --reuid "$uid" --regid "$gid" --clear-groups \
  --no-new-privs --bounding-set=-all --inh-caps=-all --ambient-caps=-all \
  -- "${command[@]}" || code=$?
exit "$code"
