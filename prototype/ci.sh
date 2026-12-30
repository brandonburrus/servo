#!/bin/bash
# Says what each system allows. Never fails, so that every answer is read.
P="$(cd "$(dirname "$0")" && pwd)"
say() { echo; echo "=== $*"; }
say system; . /etc/os-release; echo "$PRETTY_NAME $(uname -rm)"; cat /sys/kernel/security/lsm; echo
for k in kernel/apparmor_restrict_unprivileged_userns kernel/unprivileged_userns_clone user/max_user_namespaces; do echo "$k $(cat /proc/sys/$k 2>&1)"; done
python3 -c 'import ctypes;print("landlock abi",ctypes.CDLL(None).syscall(444,None,0,1))'
say "bwrap there already?"; command -v bwrap || echo no; ls -l /etc/apparmor.d/*bwrap* 2>&1
sudo apt-get update -qq; sudo apt-get install -y -qq bubblewrap >/dev/null 2>&1; bwrap --version
say "after apt install only"; bwrap --ro-bind / / --unshare-user --unshare-pid true && echo "bwrap WORKS" || echo "bwrap REFUSED"
unshare -Urm mount -t tmpfs x /mnt && echo "own namespaces WORK" || echo "own namespaces REFUSED"
cp "$(command -v bwrap)" /tmp/bwrap; /tmp/bwrap --ro-bind / / --unshare-user true && echo "bundled bwrap WORKS" || echo "bundled bwrap REFUSED"
if ! bwrap --ro-bind / / --unshare-user --unshare-pid true 2>/dev/null; then
  say "with a profile for bwrap"
  printf 'abi <abi/4.0>,\ninclude <tunables/global>\nprofile bwrap /usr/bin/bwrap flags=(unconfined) {\n  userns,\n}\n' | sudo tee /etc/apparmor.d/bwrap >/dev/null
  sudo apparmor_parser -r /etc/apparmor.d/bwrap; bwrap --ro-bind / / --unshare-user --unshare-pid true && echo "bwrap WORKS" || echo "bwrap REFUSED"
fi
say "break out"
L=--landlock; python3 "$P/sbx.py" --landlock "$P" -- true || L=
echo "landlock option: '$L'"
export HOME=/tmp/h; mkdir -p "$HOME"; sudo mkdir -p /srv/h && sudo chown "$USER" /srv/h; export HOME=/srv/h; cd "$HOME"
sed -i "s/'--disable-userns',/$(bwrap --help 2>&1 | grep -q disable-userns && echo "'--disable-userns',")/" "$P/sbx.py"
sudo cp -r "$P" /srv/proto; sudo chmod -R a+rX /srv/proto
bash /srv/proto/setup.sh; SECRET_KEY_OUTSIDE=1 python3 /srv/proto/outside.py 200 & sleep 1
python3 /srv/proto/sbx.py $L "$HOME/ws" -- bash /srv/proto/attack.sh
say "in Docker"
docker run --rm ubuntu:24.04 bash -c 'apt-get update -qq; apt-get install -y -qq bubblewrap >/dev/null 2>&1; bwrap --ro-bind / / --unshare-user --unshare-pid true && echo "root WORKS" || echo "root REFUSED"; useradd d; su d -c "bwrap --ro-bind / / --unshare-user true" && echo "user WORKS" || echo "user REFUSED"'
exit 0
