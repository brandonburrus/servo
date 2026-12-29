"""Tries one thing and writes what it saw. It judges nothing that it did not see.

try.py full|quiet|asks|outside <app> <Chromium's holder> <out> [seconds]

full     what a browser in the app needs
quiet    waits, with everything switched off that Chromium would ask Google for
asks     the same without switching anything off, to show that `quiet` would notice
outside  Chromium beside the app, without telling it so
"""

import json
import statistics
import subprocess
import sys
import tempfile
import time
import traceback
from pathlib import Path

from drive import HERE, App, Connections, net_log
from world import Datagrams, Proxy, Site

BOUNDS = [600, 0, 600, 760]


def size(path: Path) -> int:
    return int(subprocess.run(["du", "-sk", path], capture_output=True, text=True, check=True).stdout.split()[0]) // 1024


def memory(app: App) -> dict:
    """What macOS counts for each process, in MB, as Activity Monitor shows it."""
    found = {}
    for pid, name in app.processes().items():
        out = subprocess.run(["footprint", str(pid)], capture_output=True, text=True).stdout
        for line in out.splitlines():
            if "Footprint:" in line:
                number, unit = line.split("Footprint:")[1].split()[:2]
                mb = float(number) * {"KB": 1 / 1024, "MB": 1, "GB": 1024}.get(unit, 1)
                found[f"{name} {pid}"] = round(mb)
                break
    return {"total": sum(found.values()), "each": found}


def crash(path: Path) -> dict:
    """Why a process ended and where, from macOS's own report."""
    try:
        said = json.loads(path.read_text().split("\n", 1)[1])
        images = said["usedImages"]
        thread = said["threads"][said.get("faultingThread", 0)]["frames"][:18]
        return {
            "process": said.get("procName"),
            "why": [said.get("exception"), said.get("termination"), said.get("asi")],
            "where": [f"{images[it['imageIndex']].get('name')} {it.get('symbol', it['imageOffset'])}" for it in thread],
        }
    except (ValueError, KeyError, IndexError):
        return {"unread": path.read_text(errors="replace")[:3000]}


def main() -> None:
    what, app_path, holder, out = sys.argv[1], *(Path(it).resolve() for it in sys.argv[2:5])
    seconds = int(sys.argv[5]) if len(sys.argv) > 5 else 60
    out.mkdir(parents=True, exist_ok=True)
    quiet = what != "asks"
    data = Path(tempfile.mkdtemp(prefix="chromium-try-")).resolve()
    site, udp, canary = Site(), Datagrams(), Site()
    here = f"127.0.0.1:{site.port}"
    one = Proxy("one", {here, "example.com:443"})
    two = Proxy("two", {here})
    rest = Proxy("rest", set())
    started = time.time()
    seen: dict[str, object] = {"what": what, "beside": holder != app_path}

    app = App(app_path, out / f"{what}.stderr")
    net = out / f"{what}.netlog.json"
    seen["window"] = app.wait("window")
    time.sleep(2)
    if what == "full":
        seen["memory before a tab"] = memory(app)
    watch = Connections(app)
    app.say(
        do="start", bundle=str(holder), as_main_bundle=what != "outside", data=str(data),
        proxy=rest.address, quiet=quiet, net_log=str(net),
    )
    seen["loaded"], seen["initialized"] = app.wait("loaded"), app.wait("initialized")
    seen["ready"] = bool(app.wait("ready", 20))

    def tab(name: str, profile: str, proxy: Proxy, bounds: list[int], address: str = f"http://{here}/") -> None:
        app.say(
            do="open", tab=name, address=address, profile=profile, proxy=proxy.address,
            password=proxy.password, quiet=quiet, data=str(data), bounds=bounds,
        )

    began = time.monotonic()
    tab("a", "one", one, BOUNDS)
    page = app.wait("loaded_page", 30, tab="a")
    seen["first page"] = page
    seen["first page ms"] = round((time.monotonic() - began) * 1000)
    seen["title"] = app.script("a", "document.title")

    if what == "full" and app.process.poll() is None:
        full(app, seen, out, site, udp, canary, one, two, tab, here)
    elif what != "outside" and page:
        # What makes a browser ask: typing, a password, an address, a card, a page that fails, a
        # foreign language, and time.
        app.script("a", "document.getElementById('a').focus()")
        for letter in "Thiss sentense has misstakes. ":
            app.cdp("a", "Input.insertText", text=letter)
        for field in ("[name=text]", "[name=email]", "[name=address]", "[name=cc]", "#p"):
            app.script("a", f"document.querySelector('{field}').focus()")
            app.cdp("a", "Input.insertText", text="hunter2 example")
        app.script("a", "document.forms[0].requestSubmit()")
        time.sleep(2)
        tab("c", "one", one, [600, 0, 600, 300], "http://no-such-name.example/some/path")
        tab("d", "one", one, [600, 0, 600, 300], "https://example.com/")
        seen["https page"] = app.wait("loaded_page", 20, tab="d")
        time.sleep(max(0, seconds - (time.monotonic() - began)))

    seen["preferences it refused"] = [it for it in app.events if it.get("event") == "refused_preference"]
    seen["processes"] = sorted(app.processes().values())
    seen["quit"] = app.quit()
    seen["connections"] = watch.stop()
    seen["proxies"] = {
        it.name: {f"{a} {b}": it.log.count((a, b)) for a, b in sorted(set(it.log))} for it in (one, two, rest)
    }
    through = one.ports | two.ports | rest.ports
    seen["reached the site around a proxy"] = [path for path, port in site.seen if port not in through]
    seen["reached the port nobody may reach"] = canary.seen
    seen["datagrams"] = udp.seen
    seen["net log"] = net_log(net)
    seen["events"] = [it for it in app.events if it.get("event") in ("load_error", "page_gone", "not_sent", "no_tab", "app")]
    seen["disk MB"] = {"data": size(data), "Chromium": size(holder / "Contents/Frameworks"), "app": size(app_path)}
    log = data / "cef.log"
    if log.exists():
        (out / f"{what}.cef.log").write_text(log.read_text(errors="replace")[-60_000:])
    net.unlink(missing_ok=True)
    seen["said"] = app.events[-25:]
    seen["errors"] = (out / f"{what}.stderr").read_text(errors="replace")[-4000:]
    for report in (Path.home() / "Library/Logs/DiagnosticReports").glob("Chromium Try*"):
        if report.stat().st_mtime > started:
            seen.setdefault("crash reports", []).append(crash(report))
    (out / f"{what}.json").write_text(json.dumps(seen, indent=1))
    print(json.dumps(seen, indent=1))


def full(app, seen, out, site, udp, canary, one, two, tab, here) -> None:  # noqa: ANN001
    spot = {}

    def sandbox() -> None:
        # The sandbox, of each process.
        checker = out / "sandboxed"
        subprocess.run(["clang", "-o", checker, HERE / "sandboxed.c"], check=True)
        seen["sandbox"] = {
            f"{name} {pid}": subprocess.run(
                [checker, str(pid), str(Path.home() / ".zshrc")], capture_output=True, text=True
            ).stdout.strip()
            for pid, name in app.processes().items()
        }

    def reach() -> None:
        # Everything a page can reach the network with.
        seen["reach"] = json.loads(
            app.script("a", f"reach('http://127.0.0.1:{canary.port}/secret', '127.0.0.1:{udp.port}')", 30)
        )

    def profiles() -> None:
        # Two profiles at once: each with its own proxy and its own cookies.
        app.script("a", "document.cookie = 'mine=a; max-age=999'")
        before = len(two.log)
        tab("b", "two", two, [600, 0, 600, 260])
        app.wait("loaded_page", 20, tab="b")
        seen["profiles"] = {
            "cookie in one": app.script("a", "document.cookie"),
            "cookie in two": app.script("b", "document.cookie"),
            "requests through two's proxy": len(two.log) - before,
        }
        subprocess.run(["screencapture", "-x", out / "two-tabs.png"])
        app.say(do="close", tab="b")
        seen["profiles"]["closed"] = bool(app.wait("closed", 10, tab="b"))

    def click() -> None:
        # A click and typing through the developer protocol.
        where = "(() => { const r = b.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2] })()"
        x, y = spot["button"] = app.script("a", where)
        owner = sum(it.get("event") == "owner" for it in app.events)
        for kind in ("mousePressed", "mouseReleased"):
            app.cdp("a", "Input.dispatchMouseEvent", type=kind, x=x, y=y, button="left", clickCount=1)
        app.script("a", "t.focus()")
        app.cdp("a", "Input.insertText", text="typed by the model")
        seen["click by protocol"] = {
            "page saw": app.script("a", "presses"),
            "field": app.script("a", "t.value"),
            "the app counted as the owner's": sum(it.get("event") == "owner" for it in app.events) - owner,
        }
        times = []
        for _ in range(100):
            start = time.perf_counter()
            app.script("a", "1")
            times.append((time.perf_counter() - start) * 1000)
        seen["protocol round trip ms"] = {
            "median": round(statistics.median(times), 1), "p95": round(sorted(times)[94], 1)
        }
        seen["frames in a second"] = app.script(
            "a",
            "new Promise(yes => { let n = 0; const end = performance.now() + 1000;"
            " const f = now => { n++; now < end ? requestAnimationFrame(f) : yes(n) }; requestAnimationFrame(f) })",
        )
        subprocess.run(["screencapture", "-x", out / "one-tab.png"])

    def real() -> None:
        # The same from a real mouse and keyboard.
        x, y = spot["button"]
        app.script("a", "presses.length = 0; t.value = ''")
        left, top = app.script("a", "[screenX, screenY]")
        seen["where the page thinks it is"] = [left, top]
        fx, fy = app.script("a", "(() => { const r = t.getBoundingClientRect(); return [r.x + 20, r.y + 10] })()")
        press = out / "press"
        subprocess.run(["swiftc", "-o", press, HERE / "press.swift"], check=True, capture_output=True)
        owner = sum(it.get("event") == "owner" for it in app.events)
        # The view starts at 600, 0 of a window at 40, 60. Its title bar is 28 or 32 high.
        title = app.script("a", "outerHeight - innerHeight")
        seen["title bar by the page"] = title
        base = (left, top) if left >= 600 else (640, 92)
        subprocess.run([press, str(base[0] + x), str(base[1] + y), ""])
        subprocess.run([press, str(base[0] + fx), str(base[1] + fy), "by hand é"])
        time.sleep(1)
        seen["real input"] = {
            "page saw": app.script("a", "presses"),
            "field": app.script("a", "t.value"),
            "the app counted as the owner's": sum(it.get("event") == "owner" for it in app.events) - owner,
        }
        subprocess.run(["screencapture", "-x", out / "real-input.png"])

    def elsewhere() -> None:
        # A page that is not on this computer, over TLS.
        app.cdp("a", "Page.navigate", url="https://example.com/")
        seen["https page"] = app.wait("loaded_page", 20, address="https://example.com/")
        app.cdp("a", "Page.navigate", url=f"http://{here}/")
        time.sleep(2)
        seen["memory with a tab"] = memory(app)

    def breaks() -> None:
        # What breaks, and what goes with it.
        seen["killed"] = {}
        for kind in ("renderer", "gpu-process", "network.mojom.NetworkService"):
            for pid, name in app.processes().items():
                if name == kind:
                    subprocess.run(["kill", "-9", str(pid)])
            time.sleep(2)
            app.cdp("a", "Page.navigate", 10, url=f"http://{here}/")
            time.sleep(2)
            seen["killed"][kind] = {
                "app runs": app.process.poll() is None,
                "page after": app.script("a", "document.title", 10),
            }

    for step in (sandbox, reach, profiles, click, real, elsewhere, breaks):
        try:
            step()
        except Exception:
            seen[f"broke in {step.__name__}"] = traceback.format_exc()[-600:]
        if app.process.poll() is not None:
            seen["the app ended in"] = step.__name__
            return

main()
