"""Measure how soon the real Servo.app answers a key or a click with something on the screen (needs a Mac and its screen).

speed.py <Servo.app>

It takes pictures of a small spot of the screen, one after the other, and says when the first one was different: what the
owner sees as an answer, a skeleton included. The last one that changed says when all of it was there. A picture takes
some milliseconds itself, so the app was a little sooner than what is written here.
"""

import statistics
import subprocess
import sys
import time
from collections.abc import Callable
from pathlib import Path

import Quartz
from app import COMMA, COMMAND, ESCAPE, FAILED, OPTION, RETURN, App, B, Box, Screen, W, box, check, click, key, move, runs, write

K, S, TAB = 40, 1, 48
SHORTCUT = "Alt+Cmd+KeyS"
TURNS = 6
LOOKS_FOR = 2.5
GOAL = 40
"""What a person takes for at once, in milliseconds."""


def picture(of: Box) -> bytes:
    left, top, right, bottom = of
    rect = Quartz.CGRectMake(left, top, right - left, bottom - top)
    image = Quartz.CGWindowListCreateImage(rect, Quartz.kCGWindowListOptionOnScreenOnly, Quartz.kCGNullWindowID, Quartz.kCGWindowImageNominalResolution)
    return bytes(Quartz.CGDataProviderCopyData(Quartz.CGImageGetDataProvider(image))) if image else b""


def differs(one: bytes, other: bytes) -> bool:
    """A caret that blinks or a shade that moves by one is no answer."""
    if len(one) != len(other):
        return bool(one and other)
    # Every seventh point is enough for anything that a person sees.
    step = 28
    changed = sum(abs(a - b) > 6 for a, b in zip(one[1::step], other[1::step], strict=True))
    return changed > len(one) / step / 100


def press(code: int, flags: int = 0) -> None:
    for is_down in (True, False):
        event = Quartz.CGEventCreateKeyboardEvent(None, code, is_down)
        Quartz.CGEventSetFlags(event, flags)
        Quartz.CGEventPost(Quartz.kCGHIDEventTap, event)


def tap(x: float, y: float) -> None:
    for kind in (Quartz.kCGEventLeftMouseDown, Quartz.kCGEventLeftMouseUp):
        Quartz.CGEventPost(Quartz.kCGHIDEventTap, Quartz.CGEventCreateMouseEvent(None, kind, (x, y), Quartz.kCGMouseButtonLeft))


def answers(act: Callable[[], None], of: Box) -> tuple[float, float, int]:
    """When the first picture was different, and the last one, in milliseconds, and how many pictures there were."""
    before = picture(of)
    began = time.monotonic()
    act()
    looks = []
    while time.monotonic() - began < LOOKS_FOR:
        # What is in a picture was on the screen when it was asked for.
        at = time.monotonic()
        looks.append(((at - began) * 1000, picture(of)))
    first = next((at for at, it in looks if differs(before, it)), float("inf"))
    last = first
    for (_, one), (at, other) in zip(looks, looks[1:], strict=False):
        if differs(one, other):
            last = max(last, at)
    return first, last, len(looks)


def says(what: str, all_of: list[tuple[float, float, int]]) -> float:
    first = statistics.median(it[0] for it in all_of)
    last = statistics.median(it[1] for it in all_of)
    each = ", ".join(f"{it[0]:.0f}" for it in all_of)
    every = LOOKS_FOR * 1000 / statistics.median(it[2] for it in all_of)
    print(f"speed {what}: something after {first:.0f} ms, all of it after {last:.0f} ms (each: {each}; a picture every {every:.0f} ms)", flush=True)
    return first


def settings_at(app: App) -> Box:
    """The first row of the pages in the settings, from where their window comes up. A small spot takes less time to look at."""
    key(COMMA, COMMAND)
    time.sleep(2)
    left, top, *_ = box(app.window)
    Screen().show("settings")
    # Nothing was clicked in it, so this is only there if its page has the keyboard.
    key(TAB)
    write("zoom")
    typed = app.find("zoom", "AXTextField", seconds=5)
    check("the page of the settings has the keyboard", typed is not None)
    key(ESCAPE)
    key(W, COMMAND)
    time.sleep(1)
    return left + 30, top + 90, left + 150, top + 114


def main() -> None:
    app = Path(sys.argv[1]).resolve()
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    replies = [{"text": "First answer"}, {"text": "Second answer"}]
    began = time.monotonic()
    firsts = {}
    with runs(app, {"theme": "dark", "quick": SHORTCUT}, replies) as (it, _):
        check("the window is there", it.find("Message", "AXTextArea", seconds=60) is not None)
        print(f"speed the start: a message can be written after {(time.monotonic() - began) * 1000:.0f} ms", flush=True)
        time.sleep(5)
        # Their window is 940 wide in the middle of the screen, and nothing is known of it before it was open once.
        whole = Quartz.CGDisplayBounds(Quartz.CGMainDisplayID()).size
        middle = whole.width / 2, whole.height / 2
        says("the settings, the first time", [answers(lambda: press(COMMA, COMMAND), (middle[0] - 440, middle[1] - 300, middle[0] - 320, middle[1] - 240))])
        key(W, COMMAND)
        time.sleep(1)
        at = settings_at(it)

        def often(what: str, act: Callable[[], None], back: Callable[[], None], of: Box) -> None:
            found = []
            for _ in range(TURNS):
                found.append(answers(act, of))
                back()
                time.sleep(0.8)
            firsts[what] = says(what, found)

        often("the settings, again", lambda: press(COMMA, COMMAND), lambda: key(W, COMMAND), at)
        left, top, right, bottom = box(it.window)
        inside = ((left + right) / 2 + 60, (top + bottom) / 2 - 50, (left + right) / 2 + 180, (top + bottom) / 2 - 20)
        often("the search", lambda: press(K, COMMAND), lambda: key(ESCAPE), inside)
        often("the side panel", lambda: press(B, COMMAND | OPTION), lambda: key(B, COMMAND | OPTION), (right - 300, top + 20, right - 180, top + 50))
        quick = (middle[0] - 100, whole.height * 0.2 + 20, middle[0] + 20, whole.height * 0.2 + 50)
        often("the quick window", lambda: press(S, COMMAND | OPTION), lambda: key(ESCAPE), quick)

        it.press("Message", "AXTextArea")
        write("hello")
        key(RETURN)
        check("the session answers", it.find("First answer", seconds=40, starts=True) is not None)
        row = it.find("The title", seconds=10, starts=True)
        check("the session is in the sidebar", row is not None)
        add = it.find("New", "AXButton") or it.find("New", "AXPopUpButton") or it.find("New")
        if row is not None and add is not None:
            a, b, c, d = box(add)
            spot = ((a + c) / 2, (b + d) / 2)
            move(*spot)
            time.sleep(0.5)
            often("the menu for a new session", lambda: tap(*spot), lambda: key(ESCAPE), (a - 20, d + 14, a + 100, d + 44))
            click(*spot)
            it.press("New Session", starts=True)
            time.sleep(1)
            Screen().show("sessions")
        check("the app still runs", it.process.poll() is None)
    for what, first in firsts.items():
        print(f"{'fast' if first <= GOAL else 'SLOW'} {what}: {first:.0f} ms", flush=True)
    if FAILED:
        sys.exit(f"{len(FAILED)} did not hold")


if __name__ == "__main__":
    main()
