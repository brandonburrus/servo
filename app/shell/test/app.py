"""Use the browser of the real Servo.app as its owner would, and look at the pixels (needs a Mac and its screen).

app.py <Servo.app>

It clicks and types, and takes pictures of the screen. The page that it opens is of one color, so what of
it can be seen can be counted. The model answers from a script, and all files are in a home of their own.
Pictures of what went wrong are written to the log, small and as base64, since a log is all that can be read later.
"""

import base64
import contextlib
import functools
import http.server
import io
import json
import os
import shutil
import signal
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Iterator
from pathlib import Path

import ApplicationServices as Ax
import Quartz
from browser import give_a_keychain
from PIL import Image, ImageChops, ImageFilter

PAGE = b"""<!doctype html><meta charset=utf-8><title>Colors</title>
<link rel=icon type=image/svg+xml href=/icon.svg>
<style>body{margin:0;height:3000px;background:#ff00c8}button{position:absolute;left:60px;top:60px;width:120px;height:40px}</style>
<button>Buy it</button>"""
ICON = b'<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#0050ff"/></svg>'
FAILED: list[str] = []
Box = tuple[float, float, float, float]


def check(what: str, is_so: object) -> None:
    print("ok  " if is_so else "FAIL", what, flush=True)
    if not is_so:
        FAILED.append(what)


class Server(http.server.ThreadingHTTPServer):
    def server_bind(self) -> None:
        """Without a look for the name of this computer, for which macOS asks its owner about local networks."""
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self) -> None:  # noqa: N802
        is_icon = self.path == "/icon.svg"
        said = ICON if is_icon else PAGE
        self.send_response(200)
        self.send_header("Content-Type", "image/svg+xml" if is_icon else "text/html")
        self.send_header("Content-Length", str(len(said)))
        self.end_headers()
        self.wfile.write(said)

    def log_message(self, *_: object) -> None:
        pass


LIVE = """
import { createServer } from "node:http";
import { createCanvas, joinSession } from "servo-agent-plugin-sdk";
const page = `<!doctype html><title>Live</title><style>body{margin:0;height:100vh}</style><script>
new EventSource("/events").onmessage = (it) => { document.body.style.background = it.data; };
const waits = new AbortController();
setTimeout(() => waits.abort(), 1000);
fetch("http://127.0.0.1:OUTSIDE/", { mode: "no-cors", signal: waits.signal }).catch(() => {});
</script>`;
const server = createServer((request, response) => {
  const isPage = request.url !== "/events";
  response.writeHead(200, { "Content-Type": isPage ? "text/html" : "text/event-stream" });
  if (isPage) return response.end(page);
  response.write("data: #00ff00\\n\\n");
  setTimeout(() => response.write("data: #ff00c8\\n\\n"), 500);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const live = createCanvas({ name: "live", title: "Live", about: "A color", open: () => ({ url: `http://127.0.0.1:${server.address().port}/` }) });
await joinSession({ canvases: [live] });
"""
"""A plugin with a server of its own, whose page gets its color later."""

Shades = tuple[tuple[int, int], tuple[int, int], tuple[int, int]]
"""From and to, of red, green, and blue. A screen changes a color a little."""
PAGE_IS: Shades = ((200, 255), (0, 90), (130, 255))
ICON_IS: Shades = ((0, 70), (50, 115), (215, 255))
GREEN_IS: Shades = ((0, 57), (107, 157), (95, 145))


class Screen:
    """What is on the screen, in its points."""

    def __init__(self) -> None:
        with tempfile.NamedTemporaryFile(suffix=".png") as file:
            subprocess.run(["screencapture", "-x", file.name], check=True)
            self.image = Image.open(file.name).convert("RGB")
        self.image.load()
        wide = Quartz.CGDisplayBounds(Quartz.CGMainDisplayID()).size.width
        self.image = self.image.resize((int(wide), int(self.image.height * wide / self.image.width)), Image.Resampling.NEAREST)

    def of(self, shades: Shades) -> tuple[int, Box]:
        """How many points have the color, and the box around them."""
        parts = [
            part.point([255 if low <= it <= high else 0 for it in range(256)])
            for part, (low, high) in zip(self.image.split(), shades, strict=True)
        ]
        mask = functools.reduce(ImageChops.darker, parts)
        # Icons in the Dock have a few points of any color, which are no part of what is looked for.
        left, top, right, bottom = mask.filter(ImageFilter.MinFilter(9)).getbbox() or (4, 4, -4, -4)
        return mask.histogram()[255], (left - 4, top - 4, right + 4, bottom + 4)

    def show(self, name: str) -> None:
        small = self.image.resize((self.image.width * 2 // 3, self.image.height * 2 // 3))
        file = io.BytesIO()
        small.save(file, "JPEG", quality=55)
        print(f"picture {name} {base64.b64encode(file.getvalue()).decode()}", flush=True)


def value(of: object, name: str) -> object:
    error, it = Ax.AXUIElementCopyAttributeValue(of, name, None)
    return None if error else it


def names(of: object) -> list[str]:
    """Its title, its description, and its value, which are often the same."""
    said = [value(of, name) for name in ("AXTitle", "AXDescription", "AXValue")]
    return list(dict.fromkeys(it for it in said if isinstance(it, str) and it))


class App:
    def __init__(self, app: Path, home: Path, env: dict[str, str]) -> None:
        self.process = subprocess.Popen([next((app / "Contents/MacOS").iterdir())], env=env, cwd=home)
        self.env = env
        self.is_process(self.process.pid)

    def is_process(self, pid: int) -> None:
        self.top = Ax.AXUIElementCreateApplication(pid)
        Ax.AXUIElementSetMessagingTimeout(self.top, 10)

    def walk(self, of: object = None, depth: int = 0) -> object:
        for it in value(of or self.window, "AXChildren") or []:  # type: ignore[attr-defined]
            yield it, depth
            if depth < 60:
                yield from self.walk(it, depth + 1)

    @property
    def window(self) -> object:
        return value(self.top, "AXMainWindow") or (value(self.top, "AXWindows") or [None])[0]  # type: ignore[index]

    def find(self, name: str, role: str = "", seconds: float = 15, starts: bool = False) -> object:
        """What VoiceOver would read as `name`."""
        until = time.monotonic() + seconds
        while True:
            for it, _ in self.walk():
                is_it = any(said == name or (starts and said.startswith(name)) for said in names(it))
                if is_it and (not role or value(it, "AXRole") == role):
                    return it
            if time.monotonic() > until:
                return None
            time.sleep(0.3)

    def says(self) -> str:
        return " | ".join(said for it, _ in self.walk() for said in names(it))

    def press(self, name: str, role: str = "", **more: object) -> bool:
        it = self.find(name, role, **more)  # type: ignore[arg-type]
        if it is None:
            check(f"there is “{name}” to press", False)
            return False
        left, top, right, bottom = box(it)
        click((left + right) / 2, (top + bottom) / 2)
        return True

    def has_part(self, name: str) -> bool:
        """Whether the side panel has the part `name`, as a tab or in the menu of what can be opened."""
        if not self.press("Open a tab"):
            return False
        # The menu grows out of its button.
        time.sleep(0.5)
        return self.find(name, seconds=3) is not None

    def sizes(self, width: float, height: float) -> None:
        size = Ax.AXValueCreate(Ax.kAXValueCGSizeType, Quartz.CGSizeMake(width, height))
        Ax.AXUIElementSetAttributeValue(self.window, "AXSize", size)

    def end(self) -> None:
        self.process.terminate()
        self.process.wait(20)


def box(of: object) -> Box:
    _, at = Ax.AXValueGetValue(value(of, "AXPosition"), Ax.kAXValueCGPointType, None)
    _, size = Ax.AXValueGetValue(value(of, "AXSize"), Ax.kAXValueCGSizeType, None)
    return at.x, at.y, at.x + size.width, at.y + size.height


def mouse(kind: int, x: float, y: float) -> None:
    Quartz.CGEventPost(Quartz.kCGHIDEventTap, Quartz.CGEventCreateMouseEvent(None, kind, (x, y), Quartz.kCGMouseButtonLeft))
    time.sleep(0.05)


def move(x: float, y: float) -> None:
    mouse(Quartz.kCGEventMouseMoved, x - 1, y)
    mouse(Quartz.kCGEventMouseMoved, x, y)


def click(x: float, y: float) -> None:
    move(x, y)
    CLICKED[0] = time.monotonic()
    mouse(Quartz.kCGEventLeftMouseDown, x, y)
    mouse(Quartz.kCGEventLeftMouseUp, x, y)
    time.sleep(0.4)


def drag(x: float, y: float, to_x: float, to_y: float) -> None:
    move(x, y)
    mouse(Quartz.kCGEventLeftMouseDown, x, y)
    for step in range(1, 11):
        mouse(Quartz.kCGEventLeftMouseDragged, x + (to_x - x) * step / 10, y + (to_y - y) * step / 10)
    mouse(Quartz.kCGEventLeftMouseUp, to_x, to_y)
    time.sleep(0.4)


def write(text: str) -> None:
    for it in text:
        for is_down in (True, False):
            event = Quartz.CGEventCreateKeyboardEvent(None, 0, is_down)
            Quartz.CGEventKeyboardSetUnicodeString(event, len(it), it)
            Quartz.CGEventSetFlags(event, 0)
            Quartz.CGEventPost(Quartz.kCGHIDEventTap, event)
        time.sleep(0.02)


RETURN, ESCAPE, M, B, W, COMMA = 36, 53, 46, 11, 13, 43
COMMAND, SHIFT, OPTION = Quartz.kCGEventFlagMaskCommand, Quartz.kCGEventFlagMaskShift, Quartz.kCGEventFlagMaskAlternate


def key(code: int, flags: int = 0) -> None:
    CLICKED[0] = time.monotonic()
    for is_down in (True, False):
        event = Quartz.CGEventCreateKeyboardEvent(None, code, is_down)
        Quartz.CGEventSetFlags(event, flags)
        Quartz.CGEventPost(Quartz.kCGHIDEventTap, event)
        time.sleep(0.05)
    time.sleep(0.3)


CLICKED = [0.0]
"""When something was last clicked or typed."""


class Steady:
    """Look at a small spot of the page all the time, and count how often the page was not there."""

    def __init__(self, what: str, at: Box, spot: tuple[float, float] = (0.15, 0.85)) -> None:
        self.what = what
        left, top, right, bottom = at
        self.spot = Quartz.CGRectMake(left + (right - left) * spot[0], top + (bottom - top) * spot[1], 8, 8)
        self.looked, self.missed = 0, []
        self.is_over = False

    def looks(self) -> None:
        before = time.monotonic()
        while not self.is_over:
            image = Quartz.CGWindowListCreateImage(self.spot, Quartz.kCGWindowListOptionOnScreenOnly, Quartz.kCGNullWindowID, Quartz.kCGWindowImageDefault)
            if image is None:
                continue
            blue, green, red, solid = bytes(Quartz.CGDataProviderCopyData(Quartz.CGImageGetDataProvider(image)))[:4]
            self.looked += 1
            now = time.monotonic()
            if not all(low <= it <= high for it, (low, high) in zip((red, green, blue), PAGE_IS, strict=True)):
                # A look that is not solid (255) found nothing at all, most likely a fault of the look and not of the app.
                self.missed.append((round(now - CLICKED[0], 3), (red, green, blue, solid), f"{now - before:.3f} s after the look before"))
            before = now

    def __enter__(self) -> None:
        self.thread = threading.Thread(target=self.looks)
        self.thread.start()
        time.sleep(0.2)

    def __exit__(self, *_: object) -> None:
        time.sleep(2.3)
        self.is_over = True
        self.thread.join()
        check(f"{self.what} without a flicker ({self.looked} looks, gone so long after the click: {self.missed[:6]})", self.looked > 20 and not self.missed)


def seen(what: str, is_right: object, seconds: float = 8) -> Box:
    """Wait until the count of the page's points and their box are right. It is wrong only if it stays so."""
    until = time.monotonic() + seconds
    while True:
        screen = Screen()
        count, around = screen.of(PAGE_IS)
        if is_right(count, around):  # type: ignore[operator]
            check(what, True)
            return around
        if time.monotonic() > until:
            check(f"{what} ({count} points in {around})", False)
            screen.show(what.replace(" ", "-"))
            return around


def is_whole(count: int, at: Box) -> bool:
    """Nearly nothing of the page is covered."""
    return count > 40_000 and count > 0.9 * (at[2] - at[0]) * (at[3] - at[1])


def is_about(one: Box, other: Box, by: float = 3) -> bool:
    return all(abs(a - b) <= by for a, b in zip(one, other, strict=True))


def goes_through(app: App, theme: str, address: str) -> None:
    says = lambda what: f"{theme}: {what}"  # noqa: E731
    if not app.press("Message", "AXTextArea", seconds=60):
        Screen().show(f"{theme}-start")
        print(app.says()[:3000], flush=True)
        return
    write("hello")
    key(RETURN)
    check(says("the session answers"), app.find("Hi there", seconds=40, starts=True) is not None)
    key(B, COMMAND | OPTION)
    app.has_part("Browser")
    app.press("Browser")
    app.press("Address", "AXTextField")
    write(address)
    key(RETURN)
    seen(says("the page is there"), is_whole, 40)
    # The row under it comes with the page, and what the page scrolls with.
    time.sleep(1)
    page = seen(says("the page has its place"), is_whole)
    if page[2] - page[0] < 200:
        print(app.says()[:3000], flush=True)
        return

    tabs = Screen()
    tabs.image = tabs.image.crop((int(page[0]), int(page[1]) - 90, int(page[2]), int(page[1])))
    blues, _ = tabs.of(ICON_IS)
    check(says(f"its tab has the icon of the site ({blues} points)"), 100 < blues < 400)

    def whole_again(what: str) -> None:
        seen(says(what), lambda count, at: is_whole(count, at) and is_about(at, page))

    for turn in ("the first time", "again", "a third time", "a fourth time"):
        with Steady(says(f"a menu opens {turn}"), page):
            app.press("More", "AXButton")
        with Steady(says(f"a menu closes {turn}"), page):
            key(ESCAPE)
    with Steady(says("Annotate starts"), page):
        key(M, COMMAND | SHIFT)
    whole_again("the page stays while it is annotated, in its place")
    greens, _ = Screen().of(GREEN_IS)
    check(says(f"Annotate is green while it is on ({greens} points)"), greens > 1000)
    left, top, *_ = page
    move(left + 120, top + 80)
    time.sleep(0.8)
    check(says("it names what is under the pointer"), "Buy it" in app.says())
    Screen().show(f"{theme}-annotate")
    click(left + 120, top + 80)
    write("Make it wider")
    key(RETURN)
    time.sleep(0.8)
    check(says("the note is in the message"), "Make it wider" in app.says())
    app.press("Area")
    drag(left + 40, top + 150, left + 240, top + 260)
    write("Another color here")
    key(RETURN)
    time.sleep(1.5)
    is_in = "Another color here" in (said := app.says()) and "without a picture" not in said
    check(says("the area is in the message, with a picture"), is_in)
    if not is_in:
        time.sleep(5)
        print(f"      then: {said[-1500:]}\n      5 seconds later: {app.says()[-1500:]}", flush=True)
    with Steady(says("Annotate stops"), page):
        key(M, COMMAND | SHIFT)
    seen(says("the page is there after annotating"), lambda count, at: count > 40_000 and is_about(at, page))

    app.press("More", "AXButton") or app.press("More")
    time.sleep(0.6)
    seen(says("the page is there under a menu"), lambda count, at: count > 30_000 and is_about(at, page))
    key(ESCAPE)
    app.press("New tab")
    seen(says("a new tab has no page"), lambda count, _: count < 500)
    app.press("Colors", starts=True)
    seen(says("the first tab brings its page back"), lambda count, at: count > 40_000 and is_about(at, page))

    app.press("Message", "AXTextArea")
    write("/btw why")
    time.sleep(0.6)
    key(ESCAPE)
    key(RETURN)
    seen(says("a side question has the page's place"), lambda count, _: count < 500)
    check(says("a side question is there"), app.find("Side question", seconds=5) is not None)
    Screen().show(f"{theme}-side")
    app.press("Hide", "AXButton")
    seen(says("the page comes back after the side question"), lambda count, at: count > 40_000 and is_about(at, page))

    left, top, right, bottom = box(app.window)
    app.sizes(right - left - 80, bottom - top - 100)
    time.sleep(0.5)

    def in_window(count: int, at: Box) -> bool:
        around = box(app.window)
        return count > 25_000 and at != page and at[2] <= around[2] and at[3] <= around[3] - 30

    seen(says("the page follows the window when it gets smaller"), in_window)
    app.sizes(right - left, bottom - top)
    seen(says("and when it gets its size back"), lambda count, at: count > 40_000 and is_about(at, page))
    app.press("Browse in the whole window")
    seen(says("the page takes the whole window"), lambda count, at: at[2] - at[0] > 1.2 * (page[2] - page[0]) and count > 60_000)
    Screen().show(f"{theme}-whole")
    app.press("Back to the conversation")
    seen(says("and goes back beside the conversation"), lambda count, at: count > 40_000 and is_about(at, page))
    key(B, COMMAND | OPTION)
    seen(says("the page goes with the panel"), lambda count, _: count < 500)
    key(B, COMMAND | OPTION)
    seen(says("and comes back with it"), lambda count, at: count > 40_000 and is_about(at, page))


def sets(app: App, theme: str) -> None:
    """The settings are a window of their own, and what they change has to reach the conversation in the other."""
    says = lambda what: f"{theme}: {what}"  # noqa: E731

    def turn(what: str) -> None:
        key(COMMA, COMMAND)
        app.press("Browser", "AXButton")
        app.press("Browser", "AXCheckBox")
        time.sleep(1)
        Screen().show(f"{theme}-settings-{what}")
        key(W, COMMAND)
        check(says(f"the conversation is in front again after {what}"), app.find("Message", "AXTextArea") is not None)

    turn("off")
    seen(says("the page is gone when the browser is off"), lambda count, _: count < 500)
    check(says("and there is no way to it"), app.find("Address", "AXTextField", seconds=1) is None and not app.has_part("Browser") and app.find("Terminal", "AXMenuItem", seconds=1) is not None)
    key(ESCAPE)
    turn("on")
    check(says("the way to it is back when it is on"), app.has_part("Browser"))
    key(ESCAPE)


@contextlib.contextmanager
def runs(app: Path, look: dict[str, object], replies: list[object]) -> Iterator[tuple[App, Path]]:
    """The app in a home of its own with one project, and a model that answers with `replies`."""
    here = Path(__file__).resolve().parent
    home = Path(os.path.realpath(tempfile.mkdtemp(prefix="servo-", dir="/tmp")))
    project, kept = home / "work", home / "Library/Application Support/dev.getservo.mac"
    for it in (project, kept, home / ".servo"):
        it.mkdir(parents=True)
    give_a_keychain(home)
    (home / ".servo/config.json").write_text(json.dumps({"sandbox": {"mode": "none"}, "permissions": {"mode": "all"}}))
    (kept / "workspaces.json").write_text(json.dumps({"roots": [str(project)]}))
    (kept / "look.json").write_text(json.dumps(look))
    script = home / "script.json"
    script.write_text(json.dumps(replies))
    model = subprocess.Popen(
        [sys.executable, here.parents[1] / "page/test/model.py", script], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    )
    assert model.stdout
    port = model.stdout.readline().strip()
    env = {
        **os.environ, "HOME": str(home), "SERVO_MODEL": "mock/scenario", "SERVO_BASE_URL": f"http://127.0.0.1:{port}/v1",
        "SERVO_API_KEY_ENV": "MOCK_API_KEY", "MOCK_API_KEY": "scenario-key", "SERVO_MODELS_DEV_URL": "",
    }
    running = App(app, home, env)
    try:
        yield running, home
    finally:
        running.end()
        subprocess.run([app / "Contents/Helpers/servo", "session", "stop", "--all"], env=env, stdout=subprocess.DEVNULL)
        model.terminate()


def opens_folders(app: Path, running: App, home: Path) -> None:
    """What `servo app` does with the app that runs, and what macOS then does with one that does not."""
    env = running.env
    folders = [home / "one", home / "two"]
    for it in folders:
        it.mkdir()
    done = subprocess.run([app / "Contents/Helpers/servo", "app"], cwd=folders[0], env=env, capture_output=True, text=True)
    check(f"servo app is done with the app that runs: {done.stderr.strip()}", done.returncode == 0)
    check("the folder of servo app has a new session", running.find("New session in one", seconds=30) is not None)
    Screen().show("servo-app")
    running.end()

    # It starts with this home only when macOS is told so, which `servo app` has no need for.
    given = [f"--env={name}={env[name]}" for name in env if name == "HOME" or name.startswith(("SERVO_", "MOCK_"))]
    program = next((app / "Contents/MacOS").iterdir())
    subprocess.run(["open", "-a", app, *given, folders[1]], check=True)
    pid = 0
    for _ in range(60):
        found = subprocess.run(["pgrep", "-f", f"^{program}$"], capture_output=True, text=True).stdout.split()
        if found:
            pid = int(found[0])
            break
        time.sleep(0.5)
    check("macOS starts the app with a folder", pid)
    if not pid:
        return
    running.is_process(pid)
    check("an app that starts with a folder has a new session there", running.find("New session in two", seconds=60) is not None)
    Screen().show("servo-app-start")
    os.kill(pid, signal.SIGTERM)


def shows_a_live_canvas(app: Path) -> None:
    """The page of a plugin's own server. Whether WebKit asks the window's proxy for it or goes there itself, it has to be there."""
    came: list[str] = []

    class Outside(Site):
        def do_GET(self) -> None:  # noqa: N802
            came.append(self.path)
            super().do_GET()

    outside = Server(("127.0.0.1", 0), Outside)
    threading.Thread(target=outside.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory() as folder:
        plugin = Path(folder) / "live"
        plugin.mkdir()
        (plugin / "plugin.ts").write_text(LIVE.replace("OUTSIDE", str(outside.server_port)))
        # The app has no way to name a plugin yet, so its `servo` is one that always has this.
        other = Path(folder) / "Servo.app"
        shutil.copytree(app, other, symlinks=True)
        servo = other / "Contents/Helpers/servo"
        servo.rename(servo.with_name("servo-itself"))
        servo.write_text(f'#!/bin/sh\nif [ "$1" = rpc ]; then set -- "$@" --plugin "{plugin}"; fi\nexec "$(dirname "$0")/servo-itself" "$@"\n')
        servo.chmod(0o755)
        replies = [{"run": ["canvas open live"]}, {"text": "Here it is"}]
        with runs(other, {"theme": "dark"}, replies) as (running, _):
            running.press("Message", "AXTextArea", seconds=60)
            write("show it")
            key(RETURN)
            check("live: the canvas is opened", running.find("Here it is", seconds=40, starts=True) is not None)
            seen("live: the page is there, with what its server sent later", is_whole, 20)
            Screen().show("live")
            check(f"live: the page reached nothing else ({came})", not came)
            if FAILED:
                print(running.says()[:3000], flush=True)


def main() -> None:
    app = Path(sys.argv[1]).resolve()
    site = Server(("127.0.0.1", 0), Site)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    # macOS checks all of a new app when it is first used, which takes a minute here and is not what is looked at.
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    for theme in ("dark", "light"):
        with runs(app, {"theme": theme}, [{"text": "Hi there"}]) as (running, home):
            goes_through(running, theme, f"localhost:{site.server_port}/")
            sets(running, theme)
            check(f"{theme}: the app still runs", running.process.poll() is None)
            if theme == "light":
                opens_folders(app, running, home)
    shows_a_live_canvas(app)
    if FAILED:
        sys.exit(f"{len(FAILED)} did not hold")


if __name__ == "__main__":
    main()
