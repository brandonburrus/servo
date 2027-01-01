"""Bring things from other apps to the real Servo.app, and drag a file out of it (needs a Mac and its screen).

services.py <Servo.app>

What only macOS shows: the items in the right-click menus of other apps, which also stand in the menu of each app under
Services, that they start an app that does not run, and that another app takes a file that is dragged out. Pictures are
written to the log as in app.py.
"""

import os
import signal
import subprocess
import sys
import time
from pathlib import Path

import ApplicationServices as Ax
import Quartz
from app import COMMAND, ESCAPE, FAILED, RETURN, App, Screen, box, check, click, key, mouse, move, runs, value, write
from quick import Editor, app_in_front, comes, goes, says, until

FOLDER, TEXT = "New Servo Session Here", "Send to Servo"
A, W, N = 0, 13, 45
SUPPORT = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"


def items(of: object) -> dict[str, object]:
    """The items of a menu, by name."""
    menus = [it for it in value(of, "AXChildren") or [] if value(it, "AXRole") == "AXMenu"]  # type: ignore[attr-defined]
    return {str(value(it, "AXTitle")): it for menu in menus for it in value(menu, "AXChildren") or []}  # type: ignore[attr-defined]


def picks(top: object, app: str, service: str) -> bool:
    """Pick `service` in the menu that is called as the app in front is. The right-click menu has the same ones."""
    bar = value(top, "AXMenuBar")
    own = next((it for it in value(bar, "AXChildren") or [] if value(it, "AXTitle") == app), None)  # type: ignore[attr-defined]
    if own is None:
        return False
    Ax.AXUIElementPerformAction(own, "AXPress")
    time.sleep(0.5)
    services = items(own).get("Services")
    if services is None:
        return False
    Ax.AXUIElementPerformAction(services, "AXPress")
    time.sleep(1)
    found = items(services)
    Screen().show(f"services-{app}")
    if service not in found:
        print(f"{app} offers {sorted(found)}", flush=True)
        key(ESCAPE)
        key(ESCAPE)
        return False
    Ax.AXUIElementPerformAction(found[service], "AXPress")
    return True


def chooses(top: object, menu: str, name: str) -> bool:
    bar = value(top, "AXMenuBar")
    own = next((it for it in value(bar, "AXChildren") or [] if value(it, "AXTitle") == menu), None)  # type: ignore[attr-defined]
    it = items(own).get(name) if own else None
    return it is not None and Ax.AXUIElementPerformAction(it, "AXPress") == 0


class Finder:
    def __init__(self) -> None:
        pid = subprocess.run(["pgrep", "-x", "Finder"], capture_output=True, text=True, check=True).stdout
        self.top = Ax.AXUIElementCreateApplication(int(pid.split()[0]))

    def chooses(self, folder: Path) -> None:
        subprocess.run(["open", "-R", folder], check=True)
        check("the Finder is in front", until(lambda: "Finder" in app_in_front(), 15))
        time.sleep(1.5)


def brings(app: App, home: Path, finder: Finder, editor: Editor) -> None:
    folder = home / "reports"
    folder.mkdir()
    (folder / ".mcp.json").write_text('{"mcpServers": {"one": {"command": "true"}}}')
    check("the window is there", app.find("Message", "AXTextArea", seconds=60) is not None)
    finder.chooses(folder)
    check(f"the Finder has “{FOLDER}”", picks(finder.top, "Finder", FOLDER))
    comes(app, "it opens the quick window")
    check(f"for that folder ({says(app)!r})", until(lambda: "is new to Servo" in says(app) and "reports" in says(app)))
    Screen().show("service-folder")
    key(ESCAPE)
    goes(app, "Escape closes it")
    # Its window would lie over the one that a file is dragged out of.
    check("and the Finder is in front", until(lambda: "Finder" in app_in_front()))
    key(W, COMMAND)

    editor.front()
    key(A, COMMAND)
    write("Names are cut off in the export")
    key(A, COMMAND)
    check(f"another app has “{TEXT}”", picks(editor.top, "TextEdit", TEXT))
    comes(app, "it opens the quick window too")
    check(f"with the text ({says(app)!r})", until(lambda: "Text from TextEdit" in says(app)))
    check("the other app stays in front", "TextEdit" in app_in_front())
    Screen().show("service-text")
    write("Fix it")
    key(RETURN, COMMAND)
    goes(app, "and sends both")
    check("the window comes with the session", until(lambda: "Servo" in app_in_front()))
    check("which has the text", until(lambda: "TextEdit" in app.says(), 20))
    Screen().show("service-sent")


def lies(window: object, at: tuple[float, float], size: tuple[float, float]) -> None:
    Ax.AXUIElementSetAttributeValue(window, "AXSize", Ax.AXValueCreate(Ax.kAXValueCGSizeType, Quartz.CGSizeMake(*size)))
    Ax.AXUIElementSetAttributeValue(window, "AXPosition", Ax.AXValueCreate(Ax.kAXValueCGPointType, Quartz.CGPointMake(*at)))


def goes_out(app: App, home: Path) -> None:
    """Drag a file out of `Changes` into a folder that the Finder shows."""
    out = home / "out"
    out.mkdir()
    whole = Quartz.CGDisplayBounds(Quartz.CGMainDisplayID()).size
    lies(app.window, (0, 30), (whole.width, 420))
    subprocess.run(["open", out], check=True)
    finder = Finder()
    check("the Finder shows the other folder", until(lambda: value(value(finder.top, "AXFocusedWindow"), "AXTitle") == "out", 15))
    window = value(finder.top, "AXFocusedWindow")
    lies(window, (300, 460), (500, 230))
    time.sleep(1)
    left, top, right, bottom = box(window)
    to = (right - 60, bottom - 60)
    row = app.find("limits.md", seconds=20, starts=True)
    check("Changes has the file", row is not None)
    if row is None:
        print(app.says(), flush=True)
        Screen().show("changes")
        return
    left, top, right, bottom = box(row)
    at = (left + 60, (top + bottom) / 2)
    # The first click on a window that is behind only brings it to the front.
    click(*at)
    check("a click brings Servo to the front", until(lambda: "Servo" in app_in_front()))
    time.sleep(1)
    move(*at)
    mouse(Quartz.kCGEventLeftMouseDown, *at)
    for step in range(1, 41):
        mouse(Quartz.kCGEventLeftMouseDragged, at[0] + (to[0] - at[0]) * step / 40, at[1] + (to[1] - at[1]) * step / 40)
        if step == 30:
            Screen().show("drag")
    time.sleep(1)
    mouse(Quartz.kCGEventLeftMouseUp, *to)
    check("another app has the file", until(lambda: (out / "limits.md").exists(), 10))
    check("and Servo still has it", (home / "work/limits.md").exists())
    check("a click works after that", app.press("limits.md", starts=True))
    Screen().show("dragged")


def starts(app: Path, editor: Editor) -> None:
    """The app does not run, so macOS starts it for the text. Then only the quick window is asked for."""
    program = next((app / "Contents/MacOS").iterdir())
    editor.front()
    key(A, COMMAND)
    check("the item is there without the app", picks(editor.top, "TextEdit", TEXT))
    pid = 0

    def runs_now() -> bool:
        nonlocal pid
        found = subprocess.run(["pgrep", "-f", f"^{program}"], capture_output=True, text=True).stdout.split()
        pid = int(found[0]) if found else 0
        return bool(pid)

    check("macOS starts the app", until(runs_now, 30))
    if not pid:
        return

    def layers() -> set[int]:
        shown = Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionOnScreenOnly, Quartz.kCGNullWindowID)
        return {it["kCGWindowLayer"] for it in shown if it["kCGWindowOwnerPID"] == pid}

    check("with the quick window", until(lambda: 101 in layers(), 40))
    time.sleep(6)
    Screen().show("service-start")
    check("over the other app", "TextEdit" in app_in_front())
    check("which stays", 101 in layers())
    check("and without the other one", 0 not in layers())
    os.kill(pid, signal.SIGTERM)


def main() -> None:
    app = Path(sys.argv[1]).resolve()
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    # As when the app is put into Applications.
    subprocess.run([SUPPORT, "-f", app], check=True)
    subprocess.run(["/System/Library/CoreServices/pbs", "-update"], check=False)
    editor, finder = Editor(), Finder()
    replies = [{"text": "Looked at it."}, {"to": "Write", "run": ["echo '# Limits' > limits.md"]}, {"to": "Write", "text": "Written."}]
    with runs(app, {"theme": "dark", "quick": "Alt+Cmd+KeyS"}, replies) as (running, home):
        brings(running, home, finder, editor)
        running.press("Message", "AXTextArea")
        key(N, COMMAND)
        time.sleep(1)
        # Changes are what Git says, and its own files can run commands, so the folder has to be trusted.
        subprocess.run(["git", "init", "--quiet"], cwd=home / "work", check=True)
        write("Write the limits")
        key(RETURN)
        running.press("Trust this folder", "AXButton")
        check("the file is written", until(lambda: (home / "work/limits.md").exists(), 30))
        check("the menu opens Changes", chooses(running.top, "View", "Changes"))
        goes_out(running, home)
        check("the app still runs", running.process.poll() is None)
    starts(app, editor)
    if FAILED:
        sys.exit(f"{len(FAILED)} did not hold")


if __name__ == "__main__":
    main()
