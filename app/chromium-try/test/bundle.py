"""Puts the app together, with Chromium inside it or in a folder of its own beside it.

bundle.py <built programs> <Chromium's folder> <out> inside|beside
"""

import plistlib
import shutil
import subprocess
import sys
from pathlib import Path

FRAMEWORK = "Chromium Embedded Framework.framework"
KINDS = ["", " (GPU)", " (Renderer)", " (Plugin)", " (Alerts)"]
# This signature has no team, and macOS then only loads what another signature covers with the
# first of these. A release has one team for both and doesn't need it.
ANY = "com.apple.security.cs.disable-library-validation"
JIT = "com.apple.security.cs.allow-jit"


def app(where: Path, name: str, program: Path, identifier: str, hidden: bool) -> Path:
    path = where / f"{name}.app"
    (path / "Contents/MacOS").mkdir(parents=True)
    shutil.copy2(program, path / "Contents/MacOS" / name)
    about = {
        "CFBundleName": name,
        "CFBundleIdentifier": identifier,
        "CFBundleExecutable": name,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": "0.0.0",
        "CFBundleVersion": "1",
        "LSMinimumSystemVersion": "13.0",
        "NSHighResolutionCapable": True,
        "NSSupportsAutomaticGraphicsSwitching": True,
    }
    if hidden:
        about["LSUIElement"] = True
    (path / "Contents/Info.plist").write_bytes(plistlib.dumps(about))
    return path


def sign(path: Path, allowed: list[str], scratch: Path) -> None:
    rights = scratch / "rights.plist"
    rights.write_bytes(plistlib.dumps(dict.fromkeys(allowed, True)))
    command = ["codesign", "--force", "--sign", "-", "--options", "runtime"]
    if allowed:
        command += ["--entitlements", str(rights)]
    subprocess.run([*command, str(path)], check=True, capture_output=True)


def main() -> None:
    built, chromium, out = (Path(it).resolve() for it in sys.argv[1:4])
    beside = sys.argv[4] == "beside"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    ours = app(out, "Chromium Try", built / "chromium-try", "dev.getservo.chromium-try", False)
    if beside:
        holder = out / "beside" / "Chromium.app"
        (holder / "Contents/MacOS").mkdir(parents=True)
        shutil.copy2(built / "helper", holder / "Contents/MacOS/Chromium")
        about = {
            "CFBundleIdentifier": "dev.getservo.chromium-try.chromium",
            "CFBundleExecutable": "Chromium",
            "CFBundlePackageType": "APPL",
        }
        (holder / "Contents/Info.plist").write_bytes(plistlib.dumps(about))
    else:
        holder = ours
    frameworks = holder / "Contents/Frameworks"
    frameworks.mkdir()
    subprocess.run(["ditto", chromium / FRAMEWORK, frameworks / FRAMEWORK], check=True)
    inner = frameworks / FRAMEWORK
    for library in sorted((inner / "Libraries").glob("*.dylib")):
        sign(library, [], out)
    sign(inner, [], out)
    for kind in KINDS:
        name = f"Chromium Try Helper{kind}"
        tail = kind.strip(" ()").lower() or "all"
        helper = app(
            frameworks, name, built / "helper", f"dev.getservo.chromium-try.helper.{tail}", True
        )
        sign(helper, [ANY, JIT], out)
    if beside:
        sign(holder, [ANY], out)
    sign(ours, [ANY], out)
    (out / "rights.plist").unlink()
    subprocess.run(["codesign", "--verify", "--deep", "--strict", ours], check=True)
    print(holder)


main()
