"""Measure what the spec promises of the browser in the real Servo.app (needs a Mac and its screen).

browser_speed.py <Servo.app>

How soon the first tab shows its page after the app started, also when the Mac has read nothing of Chromium since it
started (`sudo purge`, where that needs no password), what Chromium takes before there is a tab, and what the
proxy adds to a request. How soon a click is answered and a page is read is measured by `SPEED=1` in `app/page/test/browser.test.ts`.
"""

import base64
import contextlib
import http.client
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable, Iterator
from pathlib import Path

from app import COMMAND, FAILED, OPTION, RETURN, App, B, Screen, Server, Site, box, check, key, runs, write
from speed import picture, press

STARTS = 4
REQUESTS = 200
FIRSTS = 20
FORGETS_AFTER = 1.1
"""The proxy remembers for a second that a port is a job's."""


def says(what: str, took: list[float], goal: float) -> None:
    took = sorted(took)
    p95 = took[-(-len(took) * 95 // 100) - 1]
    middle = took[len(took) // 2]
    print(f"{'fast' if p95 <= goal else 'SLOW'} {what}: p95 {p95:.1f} ms, half within {middle:.1f} ms (target {goal:.0f}, {len(took)} times)", flush=True)


def processes(of: int) -> list[tuple[int, str]]:
    """The memory in MB and the program of each process that the process `of` started, those of `servo` left out."""
    listed = subprocess.run(["ps", "-axo", "pid=,ppid=,rss=,comm="], capture_output=True, text=True, check=True).stdout
    rows = [line.split(None, 3) for line in listed.splitlines()]
    return [(int(rss) // 1024, Path(name).name) for _, parent, rss, name in rows if int(parent) == of and Path(name).name != "servo"]


def rests() -> None:
    """Wait until the Mac is done with what ran before. A build keeps its Spotlight and its scanner busy for minutes."""
    until = time.monotonic() + 120
    while (load := os.getloadavg()[0]) > 2 * (os.cpu_count() or 1) and time.monotonic() < until:
        time.sleep(5)
    print(f"load: {load:.1f}", flush=True)


def own(of: int) -> int:
    return int(subprocess.run(["ps", "-o", "rss=", "-p", str(of)], capture_output=True, text=True, check=True).stdout) // 1024


def is_page(of: bytes) -> bool:
    """Whether the spot has the color of the page, which each screen shows a little differently."""
    if not of:
        return False
    blue, green, red = of[0], of[1], of[2]
    return red > 180 and green < 110 and blue > 120


def first_tab(app: App, address: str, is_first: bool) -> float | None:
    check("the window is there", app.find("Message", "AXTextArea", seconds=60) is not None)
    app.press("Message", "AXTextArea")
    write("hello")
    key(RETURN)
    check("the session answers", app.find("Hi there", seconds=40, starts=True) is not None)
    time.sleep(2)
    before = processes(app.process.pid)
    check(f"nothing of Chromium runs without a tab ({before})", not before)
    if is_first:
        print(f"memory without a tab: {own(app.process.pid)} MB in the app", flush=True)
    key(B, COMMAND | OPTION)
    app.has_part("Browser")
    app.press("Browser")
    app.press("Address", "AXTextField")
    write(address)
    _, top, right, bottom = box(app.window)
    spot = (right - 160, (top + bottom) / 2, right - 150, (top + bottom) / 2 + 10)
    began = time.monotonic()
    print("TRY asked", flush=True)
    press(RETURN)
    while time.monotonic() - began < 30:
        at = time.monotonic()
        if is_page(picture(spot)):
            if is_first:
                time.sleep(3)
                after = processes(app.process.pid)
                print(f"memory with a tab: {own(app.process.pid)} MB in the app, and {after}", flush=True)
            return (at - began) * 1000
        # Pictures without a pause keep a whole processor busy, which Chromium's processes want too.
        time.sleep(0.02)
    check("the page is there", False)
    Screen().show("first-tab")
    return None


@contextlib.contextmanager
def rpc(servo: Path) -> Iterator[Callable[[str, dict], dict]]:
    """A `servo rpc` with a home of its own, and how to call it."""
    with tempfile.TemporaryDirectory(dir="/tmp") as home:
        env = {"HOME": home, "PATH": os.environ["PATH"]}
        process = subprocess.Popen([servo, "rpc"], env=env, cwd=home, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        last = 0

        def call(method: str, params: dict) -> dict:
            nonlocal last
            last += 1
            assert process.stdin and process.stdout
            process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": last, "method": method, "params": params}) + "\n")
            process.stdin.flush()
            while True:
                said = json.loads(process.stdout.readline())
                if said.get("id") == last:
                    assert "result" in said, said
                    return said["result"]

        try:
            yield call
        finally:
            assert process.stdin
            process.stdin.close()
            process.wait(20)


def proxied(servo: Path, port: int) -> None:
    with rpc(servo) as call, tempfile.TemporaryDirectory(dir="/tmp") as project:
        call("hello", {"protocol": 1, "client": {"name": "speed", "version": "0"}})
        site = f"localhost:{port}"
        job = {"port": port, "pid": os.getpgrp()}

        def admitted(**more: object) -> tuple[str, dict[str, str]]:
            it = call("browser.proxy", {"project": project, **more})
            proof = base64.b64encode(f"servo:{it['password']}".encode()).decode()
            return it["address"], {"Proxy-Authorization": f"Basic {proof}"}

        def took(host: str, path: str, headers: dict[str, str]) -> float:
            began = time.monotonic()
            connection = http.client.HTTPConnection(host, timeout=10)
            connection.request("GET", path, headers={"Connection": "close", **headers})
            answer = connection.getresponse()
            answer.read()
            if answer.status != 200:
                check(f"{path} answers 200 and not {answer.status}", False)
            return (time.monotonic() - began) * 1000

        address, proof = admitted(allow=[site])
        direct, through = [], []
        for _ in range(REQUESTS):
            direct.append(took(f"127.0.0.1:{port}", "/", {}))
            through.append(took(address, f"http://{site}/", proof))
        middle = sorted(direct)[len(direct) // 2]
        says("added by the proxy to a request", [it - middle for it in through], 5)
        # It looks up who listens at the port.
        address, proof = admitted(ports=[job])
        firsts = []
        for _ in range(FIRSTS):
            firsts.append(took(address, f"http://{site}/", proof) - middle)
            time.sleep(FORGETS_AFTER)
        says("added to the first request to a port of a job", firsts, 60)


def main() -> None:
    app = Path(sys.argv[1]).resolve()
    site = Server(("127.0.0.1", 0), Site)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    proxied(app / "Contents/Helpers/servo", site.server_port)
    rests()
    for at, kind in enumerate(["none", "read", "three"] * 3 + ["fresh", "warm", "fresh", "warm"]):
        if kind == "fresh":
            import plistlib
            about = app / "Contents/Info.plist"
            it = plistlib.loads(about.read_bytes())
            it["CFBundleVersion"] = f"9.{at}"
            about.write_bytes(plistlib.dumps(it))
            subprocess.run([sys.executable, Path(__file__).parents[3] / "scripts/app-chromium.py", app, Path(sys.argv[2]).resolve()], check=True, capture_output=True)
        if kind != "warm":
            subprocess.run(["sudo", "-n", "purge"], check=True)
        os.environ["SERVO_TRY"] = kind
        with runs(app, {"theme": "dark"}, [{"text": "Hi there"}]) as (running, _):
            began = time.time()
            took = first_tab(running, f"localhost:{site.server_port}/", at == 0)
            print(f"=== {at} {kind}: first tab {took} ms, load {os.getloadavg()[0]:.1f}", flush=True)
    if FAILED:
        sys.exit(f"{len(FAILED)} did not hold")


if __name__ == "__main__":
    main()
