#!/usr/bin/env python3
"""Put Chromium into the Mac app and sign the app again (needs a Mac).

app-chromium.py <Servo.app> <the shell's built programs>

Chromium's sandbox lets its processes read only the app that started them, so it cannot be kept
beside the app. The build of `cef-dll-sys` has fetched it already, below `CEF_PATH` or its own
output folder.
"""

from __future__ import annotations

import os
import plistlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

FRAMEWORK = "Chromium Embedded Framework.framework"
# Chromium looks for a helper of each of these kinds by its name.
KINDS = ("", " (GPU)", " (Renderer)", " (Plugin)", " (Alerts)")
JIT = "com.apple.security.cs.allow-jit"
# A signature without a team, as this build has, loads what another one covers only with this.
ANY = "com.apple.security.cs.disable-library-validation"
# Without it the hardened runtime gives only silence, and macOS asks nobody. `servo` records.
MICROPHONE = "com.apple.security.device.audio-input"


def newest_framework(built: Path) -> Path:
    """The framework that this build was linked against."""
    places = [Path(os.environ["CEF_PATH"])] if "CEF_PATH" in os.environ else []
    places.append(built / "build")
    for place in places:
        found = [it for it in place.rglob(FRAMEWORK) if it.is_dir()]
        if found:
            return max(found, key=lambda it: it.stat().st_mtime)
    sys.exit(f"error: no {FRAMEWORK} below {', '.join(map(str, places))}")


def sign(path: Path, rights: tuple[str, ...], identity: str) -> None:
    with tempfile.NamedTemporaryFile(suffix=".plist") as file:
        file.write(plistlib.dumps(dict.fromkeys(rights, True)))
        file.flush()
        command = ["codesign", "--force", "--sign", identity, "--options", "runtime"]
        if rights:
            command += ["--entitlements", file.name]
        subprocess.run([*command, str(path)], check=True)


def helper(frameworks: Path, kind: str, program: Path, app: dict[str, object]) -> Path:
    name = f"Servo Helper{kind}"
    path = frameworks / f"{name}.app"
    (path / "Contents/MacOS").mkdir(parents=True)
    shutil.copy2(program, path / "Contents/MacOS" / name)
    tail = kind.strip(" ()").lower()
    about = {
        "CFBundleName": name,
        "CFBundleIdentifier": f"{app['CFBundleIdentifier']}.helper{'.' + tail if tail else ''}",
        "CFBundleExecutable": name,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": app["CFBundleShortVersionString"],
        "CFBundleVersion": app["CFBundleVersion"],
        "LSMinimumSystemVersion": app["LSMinimumSystemVersion"],
        "LSUIElement": True,
        "NSHighResolutionCapable": True,
        "NSSupportsAutomaticGraphicsSwitching": True,
    }
    (path / "Contents/Info.plist").write_bytes(plistlib.dumps(about))
    return path


def main() -> None:
    app, built = (Path(it).resolve() for it in sys.argv[1:3])
    identity = os.environ.get("APPLE_SIGNING_IDENTITY", "-")
    team = (ANY,) if identity == "-" else ()
    about = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    frameworks = app / "Contents/Frameworks"
    shutil.rmtree(frameworks, ignore_errors=True)
    frameworks.mkdir()
    # The bundler takes every program of the shell along.
    (app / "Contents/MacOS/chromium-helper").unlink(missing_ok=True)
    framework = frameworks / FRAMEWORK
    subprocess.run(["ditto", str(newest_framework(built)), str(framework)], check=True)
    if mark := os.environ.get("TRY_MARK"):
        (framework / "Resources/try.txt").write_text(mark)
    # From the inside out, because each signature covers those in it.
    for library in sorted((framework / "Libraries").glob("*.dylib")):
        sign(library, (), identity)
    sign(framework, (), identity)
    for kind in KINDS:
        sign(helper(frameworks, kind, built / "chromium-helper", about), (JIT, *team), identity)
    if (own := app / "Contents/Helpers/servo").exists():
        sign(own, (MICROPHONE,), identity)
    sign(app, (MICROPHONE, *team), identity)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)


if __name__ == "__main__":
    main()
