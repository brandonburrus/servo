"""A side question beside the browser: the page must never lie over it. question.py <Servo.app>"""

import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import app as own
import Quartz
from app import ESCAPE, FAILED, PAGE_IS, RETURN, App, B, COMMAND, OPTION, Screen, Server, Site, box, check, key, mouse, move, names, value, write
from browser import give_a_keychain
from PIL import Image
from window import shot


def seen() -> Screen:
    it = Screen.__new__(Screen)
    it.image = shot()
    return it


def page() -> tuple[int, tuple]:
    return seen().of(PAGE_IS)


def aside(app: App) -> tuple | None:
    """Where the question's column is."""
    it = next((it for it, _ in app.walk() if "Side question" in names(it) and value(it, "AXSubrole") == "AXLandmarkComplementary"), None)
    return box(it) if it is not None else None


def strip(what: str, does: object, app: App) -> None:
    """Pictures of what happens in the first second."""
    frames: list[tuple[float, Image.Image]] = []
    is_over = threading.Event()

    def films() -> None:
        while not is_over.is_set():
            frames.append((time.monotonic(), shot()))

    thread = threading.Thread(target=films)
    thread.start()
    does()  # type: ignore[operator]
    time.sleep(1.5)
    is_over.set()
    thread.join()
    began = own.CLICKED[0]
    said, last = [], None
    kept = []
    for at, image in frames:
        it = Screen.__new__(Screen)
        it.image = image
        count, around = it.of(PAGE_IS)
        now = (round(around[0]), round(around[2])) if count > 500 else None
        if now != last or not said:
            said.append((round(at - began, 2), now))
            kept.append(image)
        last = now
        if 0 < at - began < 0.8 and len(kept) < 14:
            kept.append(image)
    print(f"     {what}: the page is from and to {said[:20]}, of {len(frames)} looks", flush=True)
    kept = kept[-12:]
    wide, high = kept[0].width // 3, kept[0].height // 3
    sheet = Image.new("RGB", (wide * 3, high * 4))
    for n, image in enumerate(kept):
        sheet.paste(image.resize((wide, high)), (n % 3 * wide, n // 3 * high))
    it = Screen.__new__(Screen)
    it.image = sheet.resize((sheet.width * 3 // 2, sheet.height * 3 // 2))
    it.show(what.replace(" ", "-"))


def goes(app: App, zoom: float, address: str) -> None:
    says = lambda what: f"at {zoom}: {what}"  # noqa: E731
    app.press("Message", "AXTextArea", seconds=60)
    write("hello")
    key(RETURN)
    check(says("the session answers"), app.find("Hi there", seconds=40, starts=True) is not None)
    key(B, COMMAND | OPTION)
    app.press("Browser")
    app.press("Address", "AXTextField")
    write(address)
    key(RETURN)
    until = time.monotonic() + 40
    while page()[0] < 20_000 and time.monotonic() < until:
        time.sleep(0.5)
    time.sleep(1.5)
    before = page()
    check(says(f"the page is there {before}"), before[0] > 20_000)
    app.press("Message", "AXTextArea")
    write("/btw why")
    time.sleep(0.6)
    key(ESCAPE)
    strip(says("a question opens"), lambda: key(RETURN), app)
    at, now = aside(app), page()
    print(f"     {says('the question is at')} {at}, the page is {now}", flush=True)
    if at is None:
        print(app.says()[:1500], flush=True)
        check(says("the question is there"), False)
        return
    if now[0] < 500:
        check(says("there is no room for both, so the page is gone"), zoom == 1)
    else:
        check(says("the page is beside the question"), now[0] > 20_000 and now[1][2] <= at[0] + 1)
        # Its edge is between the two.
        x, y = at[0] - 4 * zoom, (at[1] + at[3]) / 2
        move(x, y)
        mouse(Quartz.kCGEventLeftMouseDown, x, y)
        over, calm, sizes = [], [], []
        for to in [*range(0, -110, -10), *range(-110, 60, 10)]:
            mouse(Quartz.kCGEventLeftMouseDragged, x + to, y)
            left, right = aside(app), page()  # The first is read before the second, so it can only be further by now.
            over.append(round(right[1][2] - left[0]))
            time.sleep(0.25)
            left, right = aside(app), page()
            calm.append(round(right[1][2] - left[0]))
            sizes.append(round(left[2] - left[0]))
        mouse(Quartz.kCGEventLeftMouseUp, x + 50, y)
        print(f"     {says('while its edge is dragged')}: it is {sizes} wide, the page is over it by {over} at once and {calm} a quarter of a second later", flush=True)
        check(says("its width follows the edge"), max(sizes) - min(sizes) > 60)
        check(says("the page is never over it while its edge is dragged"), max(over) <= 1 and max(calm) <= 1)
        time.sleep(0.5)
        seen().show(says("dragged").replace(" ", "-"))
    strip(says("the question closes"), lambda: app.press("Hide", "AXButton"), app)
    time.sleep(1)
    after = page()
    check(says(f"the page is back in its place {after}"), after[0] > 20_000 and all(abs(a - b) <= 3 for a, b in zip(before[1], after[1], strict=True)))


def main() -> None:
    app = Path(sys.argv[1]).resolve()
    site = Server(("127.0.0.1", 0), Site)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    # Zoomed out, the window has the room of one that is a third wider, which this screen has not.
    for zoom in (0.75, 1):
        home = Path(os.path.realpath(tempfile.mkdtemp(prefix="servo-", dir="/tmp")))
        project, kept = home / "work", home / "Library/Application Support/dev.getservo.mac"
        for it in (project, kept, home / ".servo"):
            it.mkdir(parents=True)
        give_a_keychain(home)
        (home / ".servo/config.json").write_text(json.dumps({"sandbox": {"mode": "none"}, "permissions": {"mode": "all"}}))
        (kept / "workspaces.json").write_text(json.dumps({"roots": [str(project)]}))
        (kept / "look.json").write_text(json.dumps({"theme": "dark", "zoom": zoom}))
        script = home / "script.json"
        script.write_text(json.dumps([{"text": "Hi there"}]))
        model = subprocess.Popen(
            [sys.executable, Path(own.__file__).resolve().parents[2] / "page/test/model.py", script], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
        )
        port = model.stdout.readline().strip()
        env = {
            **os.environ, "HOME": str(home), "SERVO_MODEL": "mock/scenario", "SERVO_BASE_URL": f"http://127.0.0.1:{port}/v1",
            "SERVO_API_KEY_ENV": "MOCK_API_KEY", "MOCK_API_KEY": "scenario-key", "SERVO_MODELS_DEV_URL": "",
        }
        running = App(app, home, env)
        try:
            goes(running, zoom, f"localhost:{site.server_port}/")
        finally:
            running.end()
            subprocess.run([app / "Contents/Helpers/servo", "session", "stop", "--all"], env=env, stdout=subprocess.DEVNULL)
            model.terminate()
    if FAILED:
        sys.exit(f"{len(FAILED)} did not hold")


if __name__ == "__main__":
    main()
