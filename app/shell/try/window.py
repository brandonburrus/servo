"""How the windows of Servo.app open, what the View menu has, and the tint of the ground. window.py <Servo.app>"""

import colorsys
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import AppKit
import ApplicationServices as Ax
import Quartz
from app import COMMAND, FAILED, App, Screen, box, check, key, value
from browser import give_a_keychain
from PIL import Image

Q, COMMA, W = 12, 43, 13
SMALL = (64, 48)


def presses() -> None:
    print(f"[t] {time.time():.3f} the settings are asked for", flush=True)
    key(COMMA, COMMAND)


def shot() -> Image.Image:
    it = Quartz.CGWindowListCreateImage(Quartz.CGRectInfinite, Quartz.kCGWindowListOptionOnScreenOnly, Quartz.kCGNullWindowID, Quartz.kCGWindowImageNominalResolution)
    wide, high = Quartz.CGImageGetWidth(it), Quartz.CGImageGetHeight(it)
    raw = bytes(Quartz.CGDataProviderCopyData(Quartz.CGImageGetDataProvider(it)))
    return Image.frombuffer("RGB", (wide, high), raw, "raw", "BGRX", Quartz.CGImageGetBytesPerRow(it), 1)


def windows(pid: int) -> dict[int, tuple[float, ...]]:
    """The windows of a program that are on the screen, without small ones such as a menu."""
    found = {}
    for it in Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionOnScreenOnly, Quartz.kCGNullWindowID):
        at = it["kCGWindowBounds"]
        if it["kCGWindowOwnerPID"] == pid and it["kCGWindowLayer"] == 0 and at["Width"] > 200 and at["Height"] > 200 and it.get("kCGWindowAlpha", 1) > 0.5:
            found[it["kCGWindowNumber"]] = (at["X"], at["Y"], at["Width"], at["Height"], round(it.get("kCGWindowAlpha", 1), 2))
    return found


class Film:
    """All that the screen shows for some seconds."""

    def __init__(self) -> None:
        self.frames: list[tuple[float, dict, Image.Image]] = []
        self.pid = 0
        self.before = shot()

    def runs(self, seconds: float) -> None:
        began = time.monotonic()
        self.began = time.time()
        while (now := time.monotonic() - began) < seconds:
            its = windows(self.pid)
            self.frames.append((now, its, shot()))

    def is_calm(self, what: str, old: set[int]) -> None:
        firsts = [n for n, (_, its, _) in enumerate(self.frames) if set(its) - old]
        if not firsts:
            check(f"{what}: a window opens", False)
            return
        first = firsts[0]
        print(f"[t] {self.began + self.frames[first][0]:.3f} seen: {what}", flush=True)
        number = next(iter(set(self.frames[-1][1]) - old), None)
        bounds = [its[number] for _, its, _ in self.frames if number in its]
        steps = [it for n, it in enumerate(bounds) if n == 0 or it != bounds[n - 1]]
        print(f"     {what}: {len(self.frames)} looks, on the screen after {self.frames[first][0]:.2f} s, at {steps[:8]}", flush=True)
        check(f"{what}: it has its size at once", len({it[:4] for it in bounds}) == 1)
        check(f"{what}: only one window opens", len({one for _, its, _ in self.frames for one in its} - old) == 1)
        x, y, wide, high, _ = bounds[-1]
        sx, sy = SMALL[0] / self.before.width, SMALL[1] / self.before.height
        area = (int(x * sx) + 1, int(y * sy) + 1, int((x + wide) * sx) - 1, int((y + high) * sy) - 1)
        tiny = lambda it: list(it.resize(SMALL, Image.Resampling.BOX).crop(area).getdata())  # noqa: E731
        start, end = tiny(self.before), tiny(self.frames[-1][2])
        worst, at, late = 0.0, first, 0.0
        for n in range(max(0, first - 3), len(self.frames)):
            now = tiny(self.frames[n][2])
            if max(self.frames[n][2].resize((1, 1), Image.Resampling.BOX, (300, 4, 500, 20)).getpixel((0, 0))) < 5:
                print(f"     {what}: the whole screen with the menu bar is black at {self.frames[n][0] - self.frames[first][0]:.2f} s", flush=True)
                continue
            wrong = sum(
                any(not min(a, b) - 20 <= c <= max(a, b) + 20 for a, b, c in zip(one, two, it, strict=True))
                for one, two, it in zip(start, end, now, strict=True)
            ) / len(now)
            if wrong > worst:
                worst, at = wrong, n
            if n >= first and sum(max(abs(a - b) for a, b in zip(two, it, strict=True)) > 14 for two, it in zip(end, now, strict=True)) / len(now) > 0.02:
                late = self.frames[n][0] - self.frames[first][0]
        print(f"     {what}: looks as at the end {late:.2f} s after it came; most of another color {worst:.1%} at {self.frames[at][0] - self.frames[first][0]:.2f} s", flush=True)
        check(f"{what}: without a flash", worst < 0.02)
        name = what.replace(" ", "-")
        for n, label in ((first, "first"), (min(first + 3, len(self.frames) - 1), "then"), (at, "worst"), (-1, "end")):
            shows(self.frames[n][2], f"{name}-{label}")


def shows(image: Image.Image, name: str) -> None:
    it = Screen.__new__(Screen)
    it.image = image
    it.show(name)


def is_near(one: tuple, other: tuple, by: float = 3) -> bool:
    return all(abs(a - b) <= by for a, b in zip(one[:4], other[:4], strict=True))


def quits(app: App) -> None:
    key(Q, COMMAND)
    try:
        app.process.wait(8)
    except subprocess.TimeoutExpired:
        print("     it had to be ended", flush=True)
        app.end()


def opens(app: Path, home: Path, env: dict, what: str) -> tuple[App, tuple]:
    film = Film()
    print(f"[t] {time.time():.3f} {what}", flush=True)
    running = App(app, home, env)
    film.pid = running.process.pid
    film.runs(9)
    film.is_calm(what, set())
    return running, next(iter(film.frames[-1][1].values()), (0, 0, 0, 0))


def menu(app: App) -> None:
    bar = value(app.top, "AXMenuBar")
    for top in value(bar, "AXChildren") or []:
        said = [
            value(it, "AXTitle")
            for sub in value(top, "AXChildren") or [] for one in value(sub, "AXChildren") or []
            for it in [one, *[deep for more in value(one, "AXChildren") or [] for deep in value(more, "AXChildren") or []]]
        ]
        said = [it for it in said if it]
        name = value(top, "AXTitle")
        if name != "Apple":
            print(f"     menu {name}: {said}", flush=True)
        if name == "View":
            check("the View menu is there and has no item for terminal sessions", len(said) > 8 and not any("terminal" in it.lower() for it in said))


def middle(image: Image.Image, at: tuple[int, int]) -> tuple[int, int, int]:
    """The usual color of a spot, each part by itself."""
    spot = image.crop((at[0] - 20, at[1] - 10, at[0] + 20, at[1] + 10))
    return tuple(sorted(part.getdata())[400] for part in spot.split())  # type: ignore[return-value]


def hue(color: tuple[int, int, int]) -> str:
    turn, light, much = colorsys.rgb_to_hls(*(it / 255 for it in color))
    return f"{color} hue {turn * 360:.0f} chroma {max(color) - min(color)}"


def main() -> None:
    app = Path(sys.argv[1]).resolve()
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    home = Path(os.path.realpath(tempfile.mkdtemp(prefix="servo-", dir="/tmp")))
    project, kept = home / "work", home / "Library/Application Support/dev.getservo.mac"
    for it in (project, kept, home / ".servo"):
        it.mkdir(parents=True)
    give_a_keychain(home)
    (home / ".servo/config.json").write_text(json.dumps({"sandbox": {"mode": "none"}, "permissions": {"mode": "all"}}))
    (kept / "workspaces.json").write_text(json.dumps({"roots": [str(project)]}))
    looks = lambda **more: (kept / "look.json").write_text(json.dumps(more))  # noqa: E731
    env = {
        **os.environ, "HOME": str(home), "SERVO_MODEL": "mock/scenario", "SERVO_BASE_URL": "http://127.0.0.1:9/v1",
        "SERVO_API_KEY_ENV": "MOCK_API_KEY", "MOCK_API_KEY": "scenario-key", "SERVO_MODELS_DEV_URL": "",
    }
    behind = subprocess.Popen([sys.executable, Path(__file__).with_name("backdrop.py")], stdin=subprocess.PIPE, text=True)

    def back(gray: int | None) -> None:
        behind.stdin.write(f"{'' if gray is None else gray}\n")
        behind.stdin.flush()
        time.sleep(1)

    screen = AppKit.NSScreen.mainScreen()
    whole, free = screen.frame().size, screen.visibleFrame()
    room = (free.origin.x, whole.height - free.origin.y - free.size.height, free.size.width, free.size.height)
    print(f"     screen {whole.width}x{whole.height}, room for windows {room}, tint in {screen.colorSpace().localizedName()}", flush=True)
    back(128)
    time.sleep(2)

    # The first start of all warms up what macOS and Chromium keep, and is the owner's first start too.
    looks(theme="dark")
    running, at = opens(app, home, env, "the first start in dark")
    check(f"the first start fills the screen ({at})", is_near(at, room))
    film = Film()
    film.pid = running.process.pid
    old = set(windows(film.pid))
    threading.Timer(0.3, presses).start()
    film.runs(9)
    film.is_calm("the settings in dark", old)
    key(W, COMMAND)
    time.sleep(1)
    old = set(windows(running.process.pid))
    film = Film()
    film.pid = running.process.pid
    threading.Timer(0.3, presses).start()
    film.runs(9)
    film.is_calm("the settings in dark again", old)
    key(W, COMMAND)
    time.sleep(1)
    menu(running)
    Ax.AXUIElementSetAttributeValue(running.window, "AXSize", Ax.AXValueCreate(Ax.kAXValueCGSizeType, Quartz.CGSizeMake(820, 560)))
    Ax.AXUIElementSetAttributeValue(running.window, "AXPosition", Ax.AXValueCreate(Ax.kAXValueCGPointType, Quartz.CGPointMake(90, 70)))
    time.sleep(1)
    mine = next(iter(windows(running.process.pid).values()))
    check(f"it can be made smaller ({mine})", mine[2] == 820)
    quits(running)
    running, at = opens(app, home, env, "a later start in dark")
    check(f"a later start has the size and the place it had ({at})", is_near(at, mine, 1))
    Ax.AXUIElementSetAttributeValue(running.window, "AXPosition", Ax.AXValueCreate(Ax.kAXValueCGPointType, Quartz.CGPointMake(*room[:2])))
    Ax.AXUIElementSetAttributeValue(running.window, "AXSize", Ax.AXValueCreate(Ax.kAXValueCGSizeType, Quartz.CGSizeMake(*room[2:])))
    time.sleep(1)
    quits(running)
    looks(theme="light")
    running, at = opens(app, home, env, "a start in light")
    check(f"made as large as the screen, it fills it again ({at})", is_near(at, room))
    film = Film()
    film.pid = running.process.pid
    old = set(windows(film.pid))
    threading.Timer(0.3, presses).start()
    film.runs(9)
    film.is_calm("the settings in light", old)
    quits(running)

    for glass in (True, False) if "tint" in sys.argv else ():
        for theme in ("dark", "light"):
            for solid in (100, 95, 70, 40, 10):
                looks(theme=theme, solid=solid, glass=glass, lights="none")
                running = App(app, home, env)
                running.find("Message", "AXTextArea", seconds=20)
                time.sleep(1.5)
                left, top, right, bottom = box(running.window)
                for gray in (128, 0, 255, None):
                    back(gray)
                    image = shot()
                    page = middle(image, (int(right - 60), int(top + (bottom - top) * 0.3)))
                    side = middle(image, (int(left + 120), int(top + (bottom - top) * 0.75)))
                    print(f"tint {'glass' if glass else 'plain'} {theme} {solid:3} on {'desktop' if gray is None else gray!s:7} ground {hue(page)} | sidebar {hue(side)}", flush=True)
                    if gray == 128 or (gray is None and glass):
                        shows(image, f"{'glass' if glass else 'plain'}-{theme}-{solid}-{gray}")
                running.end()
    behind.stdin.close()
    subprocess.run([app / "Contents/Helpers/servo", "session", "stop", "--all"], env=env, stdout=subprocess.DEVNULL)
    if FAILED:
        sys.exit(f"{len(FAILED)} did not hold")


if __name__ == "__main__":
    main()
