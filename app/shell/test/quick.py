"""Use the item in the menu bar and the quick window of the real Servo.app, over another app (needs a Mac and its screen).

quick.py <Servo.app>

What only macOS shows: the panel comes over an app that fills the screen and leaves it in front, has the keyboard at
once, and gives it back. Pictures of both are written to the log as in app.py.
"""

import subprocess
import sys
import tempfile
import time
from pathlib import Path

import ApplicationServices as Ax
import Quartz
from app import COMMAND, ESCAPE, FAILED, OPTION, RETURN, App, Box, Screen, box, check, click, key, names, runs, value, write

A, S, Z, V, W, DELETE, RIGHT, DOWN = 0, 1, 6, 9, 13, 51, 124, 125
SHORTCUT = "Alt+Cmd+KeyS"


def app_in_front() -> str:
    """The app whose menus are in the menu bar. VoiceOver takes the one with the keyboard for it, also when that is only a panel."""
    # `NSWorkspace` learns of a change only in a loop that runs.
    front = subprocess.run(["lsappinfo", "front"], capture_output=True, text=True, check=True).stdout.strip()
    return subprocess.run(["lsappinfo", "info", "-only", "name", front], capture_output=True, text=True, check=True).stdout


def window_in_front() -> str:
    for it in Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionOnScreenOnly, Quartz.kCGNullWindowID):
        if it["kCGWindowLayer"] == 0:
            return str(it["kCGWindowOwnerName"])
    return ""


def panel(app: App) -> Box | None:
    """Where the panel is, while it is on the screen."""
    for it in Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionOnScreenOnly, Quartz.kCGNullWindowID):
        if it["kCGWindowOwnerPID"] == app.process.pid and it["kCGWindowLayer"] == 101:
            at = it["kCGWindowBounds"]
            return at["X"], at["Y"], at["X"] + at["Width"], at["Y"] + at["Height"]
    return None


def until(is_so: object, seconds: float = 6) -> bool:
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if is_so():  # type: ignore[operator]
            return True
        time.sleep(0.05)
    return False


def comes(app: App, what: str) -> None:
    check(what, until(lambda: panel(app) is not None))
    time.sleep(0.5)


def goes(app: App, what: str) -> None:
    check(what, until(lambda: panel(app) is None))
    time.sleep(0.2)


def parts(app: App) -> list[object]:
    """All that is in the panel, for VoiceOver."""
    windows = [it for it in value(app.top, "AXWindows") or [] if box(it) == panel(app)]  # type: ignore[attr-defined]
    return [it for window in windows for it, _ in app.walk(window)]  # type: ignore[attr-defined]


def says(app: App) -> str:
    return " | ".join(said for it in parts(app) for said in names(it))


def typed(app: App) -> str:
    return next((str(value(it, "AXValue") or "") for it in parts(app) if value(it, "AXRole") == "AXTextArea"), "")


def press(app: App, name: str) -> None:
    it = next((it for it in parts(app) if any(said.startswith(name) for said in names(it))), None)
    check(f"there is “{name}” in the panel", it is not None)
    if it is not None:
        left, top, right, bottom = box(it)
        click((left + right) / 2, (top + bottom) / 2)


def item(app: App) -> object:
    """The item in the menu bar."""
    bar = value(app.top, "AXExtrasMenuBar")
    return next(iter(value(bar, "AXChildren") or []), None) if bar else None  # type: ignore[call-overload]


def press_item(app: App) -> None:
    left, top, right, bottom = box(item(app))
    click((left + right) / 2, (top + bottom) / 2)


class Editor:
    """Another app that the owner works in."""

    def __init__(self) -> None:
        file = Path(tempfile.mkdtemp(prefix="other-", dir="/tmp")) / "other.txt"
        file.write_text("")
        subprocess.run(["open", "-a", "TextEdit", file], check=True)
        check("the other app has a window", until(lambda: window_in_front() == "TextEdit", 30))
        pid = subprocess.run(["pgrep", "-nx", "TextEdit"], capture_output=True, text=True, check=True).stdout
        self.top = Ax.AXUIElementCreateApplication(int(pid))

    def front(self) -> None:
        Ax.AXUIElementSetAttributeValue(self.top, "AXFrontmost", True)
        check("the other app is in front", until(lambda: "TextEdit" in app_in_front()))
        time.sleep(0.5)

    @property
    def window(self) -> object:
        return value(self.top, "AXFocusedWindow") or (value(self.top, "AXWindows") or [None])[0]  # type: ignore[index]

    def text(self) -> str:
        return str(value(value(self.top, "AXFocusedUIElement"), "AXValue") or "")

    def fills(self, is_full: bool) -> None:
        Ax.AXUIElementSetAttributeValue(self.window, "AXFullScreen", is_full)
        check(f"the other app {'fills' if is_full else 'leaves'} the screen", until(lambda: bool(value(self.window, "AXFullScreen")) is is_full))
        time.sleep(2)


def goes_through(app: App, editor: Editor, theme: str) -> None:
    check("the window is there", app.find("Message", "AXTextArea", seconds=60) is not None)
    check("the item is in the menu bar", until(lambda: item(app) is not None))
    editor.front()
    # By then the app has made the window of its settings, which nobody sees.
    time.sleep(3)
    check("the other app stays in front while the settings are made ready", "TextEdit" in app_in_front())
    key(A, COMMAND)
    key(DELETE)

    key(S, COMMAND | OPTION)
    comes(app, "the shortcut opens the quick window")
    Screen().show(f"{theme}-quick")
    check("the other app stays in front", "TextEdit" in app_in_front())
    write("Make a thing")
    check(f"it has the keyboard at once ({typed(app)!r})", until(lambda: typed(app) == "Make a thing"))
    check("the other app got nothing of it", editor.text() == "")
    key(ESCAPE)
    goes(app, "Escape closes it")
    write("mine")
    check(f"the other app has the keyboard again ({editor.text()!r})", until(lambda: editor.text() == "mine"))

    subprocess.run(["pbcopy"], input=b" and another", check=True)
    key(S, COMMAND | OPTION)
    comes(app, "it opens again")
    check("what was typed is still there", until(lambda: typed(app) == "Make a thing"))
    key(RIGHT)
    key(V, COMMAND)
    check(f"it takes what was copied ({typed(app)!r})", until(lambda: typed(app) == "Make a thing and another"))
    key(Z, COMMAND)
    check(f"and undoes that ({typed(app)!r})", until(lambda: typed(app) == "Make a thing"))
    key(DOWN)
    time.sleep(0.6)
    Screen().show(f"{theme}-list")
    key(ESCAPE)
    key(RETURN)
    goes(app, "it goes away once the message is sent")
    check("the window stays behind", "TextEdit" in app_in_front())

    press_item(app)
    comes(app, "the item opens its menu")
    check(f"which shows the session that works ({says(app)!r})", until(lambda: "Working" in says(app)))
    Screen().show(f"{theme}-menu")
    here, there = panel(app), box(item(app))
    check(f"and is under the item ({here}, {there})", here is not None and here[0] < there[0] and there[2] < here[2] and abs(here[1] - there[3]) < 8)
    press_item(app)
    goes(app, "the item closes it")
    press_item(app)
    comes(app, "the menu opens once more")
    click(300, 500)
    goes(app, "a click elsewhere closes it")

    editor.front()
    editor.fills(True)
    key(S, COMMAND | OPTION)
    comes(app, "the quick window comes over an app that fills the screen")
    check("which stays there", bool(value(editor.window, "AXFullScreen")) and "TextEdit" in app_in_front())
    Screen().show(f"{theme}-full")
    key(S, COMMAND | OPTION)
    goes(app, "the shortcut closes it too")
    editor.fills(False)

    # The window's page does the work, and has to when nobody has seen it for a while.
    press_item(app)
    comes(app, "the menu is there for the window")
    press(app, "Open Servo")
    check("the window comes to the front", until(lambda: "Servo" in app_in_front()))
    check("with the session in it", app.find("The title", seconds=10, starts=True) is not None)
    key(W, COMMAND)
    check("and is closed", until(lambda: window_in_front() != "Servo"))
    editor.front()
    time.sleep(8)
    key(S, COMMAND | OPTION)
    comes(app, "the quick window opens without the other window")
    write("Once more")
    key(RETURN, COMMAND)
    goes(app, "and sends")
    check("Command and Return bring the window", until(lambda: "Servo" in app_in_front()))
    check("with the new session", app.find("Second answer", seconds=20, starts=True) is not None)
    Screen().show(f"{theme}-opened")


def main() -> None:
    app = Path(sys.argv[1]).resolve()
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    editor = Editor()
    for theme in ("dark", "light"):
        replies = [{"text": "First answer", "pause": 8}, {"text": "Second answer"}]
        with runs(app, {"theme": theme, "quick": SHORTCUT}, replies) as (running, _):
            goes_through(running, editor, theme)
            check(f"{theme}: the app still runs", running.process.poll() is None)
    if FAILED:
        sys.exit(f"{len(FAILED)} did not hold")


if __name__ == "__main__":
    main()
