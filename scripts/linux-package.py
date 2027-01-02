#!/usr/bin/env python3
"""Pack the Linux app into a `.deb` (needs `dpkg-deb`).

linux-package.py <servo-agent-app> <servo> <folder>

It holds the app and the `servo` of the same version, which gives the package its version. Tauri's
own packer is not used, because it names the package and its desktop file after the product, which
is "Servo".
"""

from __future__ import annotations

import hashlib
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NAME = "servo-agent-app"
# The app's identifier, by which a desktop finds the icon of a window and of a notification.
ID = "dev.getservo.app"

NEEDS = (
    "libwebkit2gtk-4.1-0",
    "libgtk-3-0",
    "bubblewrap",
    "xdg-dbus-proxy",
    "util-linux",
    "curl",
    "ca-certificates",
)

DESKTOP = f"""\
[Desktop Entry]
Type=Application
Name=Servo
Comment=An AI coding agent
Exec=servo-app
Icon={ID}
Terminal=false
Categories=Development;
StartupWMClass=servo-app
"""

# The same rule as Ubuntu has for other browsers of WebKit: nothing is refused, and the program may
# make the namespace of users that WebKit's sandbox needs, which Ubuntu refuses to programs without
# a rule.
APPARMOR = """\
abi <abi/4.0>,
include <tunables/global>

profile servo-app /usr/bin/servo-app flags=(unconfined) {
  userns,

  include if exists <local/servo-app>
}
"""

# Who sits at the computer may start the updater as root, with an administrator's password.
POLKIT = f"""\
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE policyconfig PUBLIC "-//freedesktop//DTD PolicyKit Policy Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/PolicyKit/1/policyconfig.dtd">
<policyconfig>
  <action id="{ID}.update">
    <description>Update Servo</description>
    <message>Updating Servo needs the password of an administrator</message>
    <icon_name>{ID}</icon_name>
    <defaults>
      <allow_any>no</allow_any>
      <allow_inactive>no</allow_inactive>
      <allow_active>auth_admin</allow_active>
    </defaults>
    <annotate key="org.freedesktop.policykit.exec.path">/usr/lib/{NAME}/update</annotate>
  </action>
</policyconfig>
"""

# A system without AppArmor, or with one that is too old for the rule, does not need it.
AFTER_INSTALL = """\
#!/bin/sh
set -e
if [ "$1" = configure ] && aa-enabled --quiet 2>/dev/null; then
  apparmor_parser --replace --write-cache /etc/apparmor.d/servo-app || true
fi
"""
AFTER_REMOVE = """\
#!/bin/sh
set -e
if [ "$1" = purge ]; then
  rm -f /etc/apparmor.d/local/servo-app
fi
"""
BEFORE_REMOVE = """\
#!/bin/sh
set -e
if [ "$1" = remove ] && aa-enabled --quiet 2>/dev/null; then
  apparmor_parser --remove /etc/apparmor.d/servo-app 2>/dev/null || true
fi
"""


def debian_version(version: str) -> str:
    """`0.15.0-rc.1` is older than `0.15.0` for `apt` only when it is written with a tilde."""
    if not re.fullmatch(r"\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?", version):
        raise SystemExit(f"{version!r} is not a version")
    return version.replace("-", "~", 1)


def newest_glibc(program: bytes) -> str:
    """The version of the C library that the program needs, at most that of where it was built."""
    found = {tuple(map(int, it.split(b"."))) for it in re.findall(rb"\0GLIBC_(2\.\d+)", program)}
    if not found:
        raise SystemExit("the app names no version of glibc")
    return ".".join(map(str, max(found)))


def control(version: str, architecture: str, size: int, glibc: str) -> str:
    needs = ", ".join((f"libc6 (>= {glibc})", *NEEDS))
    return f"""\
Package: {NAME}
Version: {version}
Architecture: {architecture}
Maintainer: Servo (https://getservo.dev)
Installed-Size: {size}
Depends: {needs}
Recommends: pkexec | policykit-1, pulseaudio-utils | alsa-utils
Section: devel
Priority: optional
Homepage: https://getservo.dev
Description: AI coding agent, as an app
 Servo works in your projects with the model that you choose. This is its app
 for the desktop, with the servo command for the terminal.
"""


def write(path: Path, text: str, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(mode)


def copy(source: Path, path: Path, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, path)
    path.chmod(mode)


def stage(app: Path, servo: Path, root: Path, version: str, architecture: str) -> None:
    copy(app, root / "usr/bin/servo-app", 0o755)
    copy(servo, root / "usr/bin/servo", 0o755)
    copy(ROOT / "app/shell/linux/update", root / f"usr/lib/{NAME}/update", 0o755)
    write(root / f"usr/share/polkit-1/actions/{ID}.update.policy", POLKIT)
    write(root / f"usr/share/applications/{ID}.desktop", DESKTOP)
    copy(ROOT / "app/shell/icons/icon.png", root / f"usr/share/icons/hicolor/512x512/apps/{ID}.png")
    copy(ROOT / "LICENSE.md", root / f"usr/share/doc/{NAME}/copyright")
    write(root / "etc/apparmor.d/servo-app", APPARMOR)
    files = sorted(it for it in root.rglob("*") if it.is_file())
    sums = []
    for it in files:
        found = hashlib.md5(it.read_bytes(), usedforsecurity=False).hexdigest()
        sums.append(f"{found}  {it.relative_to(root)}\n")
    about = root / "DEBIAN"
    write(about / "md5sums", "".join(sums))
    size = sum(it.stat().st_size for it in files) // 1024
    write(about / "control", control(version, architecture, size, newest_glibc(app.read_bytes())))
    # What the owner changes in it stays through an update.
    write(about / "conffiles", "/etc/apparmor.d/servo-app\n")
    write(about / "postinst", AFTER_INSTALL, 0o755)
    write(about / "prerm", BEFORE_REMOVE, 0o755)
    write(about / "postrm", AFTER_REMOVE, 0o755)
    for it in root.rglob("*"):
        if it.is_dir():
            it.chmod(0o755)


def run(*command: str | Path) -> str:
    return subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True).stdout.strip()


def main() -> None:
    if len(sys.argv) != 4:
        raise SystemExit(__doc__)
    app, servo, folder = (Path(it).resolve() for it in sys.argv[1:])
    version = debian_version(run(servo, "--version").split()[0])
    architecture = run("dpkg", "--print-architecture")
    package = folder / f"{NAME}_{version}_{architecture}.deb"
    folder.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as at:
        root = Path(at, "root")
        root.mkdir(mode=0o755)
        stage(app, servo, root, version, architecture)
        # As older systems of Debian can read it, and the same files give the same package.
        run("dpkg-deb", "--root-owner-group", "-Zxz", "--build", root, package)
    print(package)


if __name__ == "__main__":
    main()
