"""Hold the browser of the Mac app to what was promised of it (needs a Mac and its screen).

browser.py <app> [seconds]

`app` is the example `browser` with Chromium put into it. It opens pages of its own, fills in what makes
a browser ask somebody, and waits. Everything has to go through the proxy, and nothing may go to anybody
that no page asked for. After a few minutes Chromium would start a model of its own, so a run that is to
show that it does not takes 300 seconds.
"""

import base64
import http.server
import json
import queue
import socketserver
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import urlsplit

PAGE = b"""<!doctype html><html lang=de><meta charset=utf-8><title>The page</title>
<p>Das ist eine Seite in einer anderen Sprache, die ein Browser gern uebersetzen wuerde.</p>
<button id=b onclick="document.title = 'pressed ' + event.isTrusted">Press</button>
<form action=/sent><input name=email autocomplete=email><input name=address autocomplete=street-address>
<input name=cc autocomplete=cc-number><input name=p type=password autocomplete=current-password>
<textarea name=t spellcheck=true></textarea></form>"""
# Another site, which the page has in a frame.
SHOP = "shop.example"
INVOICES = b"an invoice\n" * 30_000
FAILED = []


def check(what: str, is_so: object) -> None:
    print("ok  " if is_so else "FAIL", what, flush=True)
    if not is_so:
        FAILED.append(what)


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self) -> None:  # noqa: N802
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, *_: object) -> None:
        pass


class Proxy(http.server.BaseHTTPRequestHandler):
    """Answers for the test's own site, and remembers who else was asked for."""

    protocol_version = "HTTP/1.1"
    own = ""
    others: list[tuple[str, str]] = []
    profiles: set[str] = set()

    def handle_any(self) -> None:
        said = self.headers.get("Proxy-Authorization", "")
        password = base64.b64decode(said.removeprefix("Basic ")).decode().partition(":")[2]
        where = self.path if self.command == "CONNECT" else urlsplit(self.path).netloc
        if not password and where in (self.own, SHOP):
            self.answer(407, b"", "Proxy-Authenticate", 'Basic realm="servo"')
        elif where not in (self.own, SHOP):
            self.others.append((password, self.path))
            self.answer(403, b"")
        elif self.path.endswith("/invoices"):
            self.answer(200, INVOICES, "Content-Disposition", 'attachment; filename="invoices 2026.zip"')
        else:
            self.profiles.add(password)
            self.answer(200, PAGE, "Set-Cookie", f"who={password}; Max-Age=9000")

    do_GET = do_POST = do_HEAD = do_CONNECT = handle_any  # noqa: N815

    def answer(self, status: int, body: bytes, name: str = "X-Test", value: str = "1") -> None:
        self.send_response(status)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_: object) -> None:
        pass


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True


def serve(handler: type) -> str:
    server = Server(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"127.0.0.1:{server.server_port}"


class App:
    def __init__(self, app: Path, home: Path) -> None:
        program = next((app / "Contents/MacOS").iterdir())
        self.process = subprocess.Popen(
            [program], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env={"HOME": str(home)}
        )
        self.heard: queue.Queue[dict] = queue.Queue()
        self.kept: list[dict] = []
        self.last = 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self) -> None:
        assert self.process.stdout
        for line in self.process.stdout:
            self.heard.put(json.loads(line))

    def say(self, **line: object) -> None:
        assert self.process.stdin
        self.process.stdin.write(json.dumps(line) + "\n")
        self.process.stdin.flush()

    def wait(self, is_it: object, seconds: float = 20) -> dict | None:
        until = time.monotonic() + seconds
        for at, it in enumerate(self.kept):
            if is_it(it):  # type: ignore[operator]
                return self.kept.pop(at)
        while (left := until - time.monotonic()) > 0:
            try:
                it = self.heard.get(timeout=left)
            except queue.Empty:
                break
            if is_it(it):  # type: ignore[operator]
                return it
            self.kept.append(it)
        return None

    def open(self, tab: str, address: str, profile: str, shown: bool = True) -> dict | None:
        place = {"x": 450, "y": 40, "width": 450, "height": 560, "is_shown": shown}
        self.say(
            do="open", tab=tab,
            open={"tab": tab, "address": address, "profile": profile, "password": f"{profile}-key", "place": place},
        )
        return self.wait(lambda it: it.get("opened", {}).get("tab") == tab)

    def cdp(self, tab: str, method: str, frame: str = "", **params: object) -> dict:
        self.last += 1
        number = self.last
        message = {"id": number, "method": method, "params": params}
        self.say(do="send", tab=tab, message=message | ({"sessionId": frame} if frame else {}))

        def is_it(it: dict) -> bool:
            said = it.get("said", {})
            return said.get("tab") == tab and json.loads(said["message"]).get("id") == number

        answer = self.wait(is_it, 10)
        return json.loads(answer["said"]["message"]).get("result", {}) if answer else {}

    def script(self, tab: str, text: str) -> object:
        answer = self.cdp(tab, "Runtime.evaluate", expression=text, returnByValue=True, awaitPromise=True)
        return answer.get("result", {}).get("value")

    def becomes(self, tab: str, text: str, wanted: object, seconds: float = 20) -> bool:
        """Whether a script gives what is wanted, now or soon."""
        until = time.monotonic() + seconds
        while (got := self.script(tab, text)) != wanted:
            if time.monotonic() > until:
                print(f"     {text} is {got!r}")
                return False
            time.sleep(0.3)
        return True

    def children(self) -> list[str]:
        """The commands of Chromium's processes."""
        out = subprocess.run(["ps", "-axo", "ppid=,command="], capture_output=True, text=True, check=True).stdout
        rows = (line.strip().split(maxsplit=1) for line in out.splitlines())
        return [it[1] for it in rows if len(it) == 2 and it[0] == str(self.process.pid)]


def give_a_keychain(home: Path) -> None:
    """Chromium keeps the key of its cookies there, and without one macOS asks and everything waits."""
    (home / "Library/Keychains").mkdir(parents=True)
    (home / "Library/Preferences").mkdir()
    # Not "login", which macOS opens with the password of the account.
    path = str(home / "Library/Keychains/test.keychain-db")
    for words in (
        ["create-keychain", "-p", "test", path],
        ["default-keychain", "-d", "user", "-s", path],
        ["list-keychains", "-d", "user", "-s", path],
        ["unlock-keychain", "-p", "test", path],
        ["set-keychain-settings", path],
    ):
        subprocess.run(["security", *words], check=True, env={"HOME": str(home), "PATH": "/usr/bin:/bin"})


def keeps_cookies(path: Path, home: Path, page: str) -> None:
    """The key is in the keychain under a name of its own, and what it locks can be read by the next start."""
    env = {"HOME": str(home), "PATH": "/usr/bin:/bin"}
    for name, is_there in (("Servo Safe Storage", True), ("Chromium Safe Storage", False)):
        asked = subprocess.run(["security", "find-generic-password", "-s", name], env=env, capture_output=True)
        check(f"the keychain has {'an' if is_there else 'no'} entry “{name}”", (asked.returncode == 0) == is_there)
    # Chromium marks what it locked with this key with "v11" where its data is not in Chrome's own folder.
    kept = [
        row
        for file in (home / ".servo/browser/chromium").rglob("Cookies")
        for row in sqlite3.connect(f"file:{file}?mode=ro", uri=True).execute("select value, encrypted_value from cookies")
    ]
    check(f"cookies are kept, and encrypted: {[(plain, locked[:3]) for plain, locked in kept]}", kept and all(not plain and locked[:3] == b"v11" for plain, locked in kept))
    app = App(path, home)
    app.say(do="start", proxy={"address": serve(Proxy)})
    app.wait(lambda it: it.get("did") == "start", 40)
    app.open("again", page, "one")
    all_of_it = "Network.getAllCookies"
    is_there = app.becomes("again", "document.title", "The page", 40)
    check("the next start opens a page, and macOS asks nothing", is_there)
    names = [it["name"] for it in app.cdp("again", all_of_it).get("cookies", [])] if is_there else []
    check(f"and still has the cookies: {names}", "who" in names)
    assert app.process.stdin
    app.process.stdin.close()
    try:
        app.process.wait(20)
    except subprocess.TimeoutExpired:
        app.process.kill()


def downloads(app: App, home: Path) -> None:
    """A page gives a file, which is there only after a yes."""
    folder = home / ".servo/browser/downloads"

    link = "l = document.createElement('a'); l.href = '/invoices'; l.style = 'position:fixed;inset:0;z-index:9'; document.body.append(l); 1"
    app.script("a", link)

    def asked() -> dict:
        # A real click, because Chromium lets a page start only one download by itself.
        for kind in ("mousePressed", "mouseReleased"):
            app.cdp("a", "Input.dispatchMouseEvent", type=kind, x=200, y=300, button="left", clickCount=1)
        return (app.wait(lambda it: it.get("gives", {}).get("tab") == "a", 10) or {}).get("gives", {})

    def over(id: int) -> dict:
        is_it = lambda it: it.get("id") == id and it.get("is") in ("done", "stopped")  # noqa: E731
        said = app.wait(lambda it: is_it(it.get("writes", {})), 10) or {}
        return said.get("writes", {})

    wants = asked()
    check(f"a file that a page gives is asked about: {wants}", wants.get("name") == "invoices 2026.zip" and wants.get("size") == len(INVOICES))
    time.sleep(1)
    check("and is not in its folder before that", not list(folder.iterdir()))
    app.say(do="take", tab="a", id=wants.get("id", 0), is_taken=False)
    time.sleep(1)
    check("nor after a no", not list(folder.iterdir()))
    wants = asked()
    app.say(do="take", tab="a", id=wants.get("id", 0), is_taken=True)
    done = over(wants.get("id", 0))
    file = folder / done.get("file", "none")
    is_whole = file.is_file() and file.read_bytes() == INVOICES
    check(f"after a yes it is there, and whole: {done}", done.get("is") == "done" and is_whole)
    marked = subprocess.run(["xattr", "-p", "com.apple.quarantine", file], capture_output=True, text=True, check=False).stdout
    check(f"and marked as downloaded: {marked.strip()}", ";Servo;" in marked)
    app.script("a", "l.remove()")
    check("and the page stays", app.script("a", "document.title") is not None)


def forgets(app: App) -> None:
    """What the settings do for one site: any page of the profile deletes its cookies."""
    host = Proxy.own.split(":")[0]
    all_of_it = app.cdp("b", "Network.getAllCookies").get("cookies", [])
    own = [it for it in all_of_it if it["domain"] == host]
    check(f"the cookies of a site can be listed: {len(own)}", own)
    for it in own:
        app.cdp("b", "Network.deleteCookies", name=it["name"], domain=it["domain"], path=it["path"])
    app.cdp("b", "Storage.clearDataForOrigin", origin=f"http://{host}", storageTypes="all")
    check("and deleted", app.script("b", "document.cookie") == "")
    check("and those of another profile stay", app.script("a", "document.cookie") == "who=one-key")


def main() -> None:
    path = Path(sys.argv[1]).resolve()
    seconds = int(sys.argv[2]) if len(sys.argv) > 2 else 30
    began = time.monotonic()
    Proxy.own = serve(Site)
    home = Path(tempfile.mkdtemp()).resolve()
    give_a_keychain(home)
    app = App(path, home)
    app.say(do="start", proxy={"address": serve(Proxy)})
    started = app.wait(lambda it: it.get("did") == "start", 40)
    check(f"Chromium starts: {started}", started and not started["error"])

    page = f"http://{Proxy.own}/"
    check("a tab opens", app.open("a", page, "one"))
    is_there = app.becomes("a", "document.title", "The page", 40)
    check("its page is there", is_there)
    if not is_there:
        print("     ", app.script("a", "location.href + ' ' + document.body?.innerText"), Proxy.profiles, Proxy.others)
    middle = "(() => { const r = b.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2] })()"
    x, y = app.script("a", middle) or (0, 0)
    for kind in ("mousePressed", "mouseReleased"):
        app.cdp("a", "Input.dispatchMouseEvent", type=kind, x=x, y=y, button="left", clickCount=1)
    check("a click through the protocol is a real one", app.becomes("a", "document.title", "pressed true", 5))
    check("and is not taken for the owner's", not app.wait(lambda it: "touched" in it, 0.5))
    size = app.script("a", "[innerWidth, innerHeight]")
    check(f"it is as large as its place: {size}", size == [450, 560])

    # While the owner annotates, the app shows a picture of the page, which itself is far from the window.
    app.say(do="place", tab="a", place={"x": -30000, "y": 40, "width": 450, "height": 560, "is_shown": True})
    placed = app.wait(lambda it: it.get("did") == "place", 5)
    check(f"a page can go out of sight: {placed}", placed and not placed["error"])
    time.sleep(1)
    before = app.cdp("a", "Page.captureScreenshot").get("data")
    app.script("a", "document.body.style.cssText = 'background: red; height: 3000px'")
    time.sleep(1)
    after = app.cdp("a", "Page.captureScreenshot").get("data")
    check("and is still drawn there", before and after and before != after)
    app.cdp("a", "Input.dispatchMouseEvent", type="mouseWheel", x=200, y=200, deltaX=0, deltaY=300)
    check("and still scrolls", app.becomes("a", "scrollY > 0", True, 5))
    check("and keeps its size", app.script("a", "[innerWidth, innerHeight]") == size)
    app.script("a", "document.body.style.cssText = ''")
    app.say(do="place", tab="a", place={"x": 450, "y": 40, "width": 450, "height": 560, "is_shown": True})

    # A frame of another site has a process of its own, and is talked to through its tab.
    app.cdp("a", "Target.setAutoAttach", autoAttach=True, waitForDebuggerOnStart=False, flatten=True)
    at = "position:fixed;left:50px;top:200px;width:300px;height:200px;border:0"
    app.script("a", f"f = document.createElement('iframe'); f.style = '{at}'; f.src = 'http://{SHOP}/'; document.body.append(f); 1")

    def is_frame(it: dict) -> bool:
        said = json.loads(it.get("said", {}).get("message", "{}"))
        return said.get("method") == "Target.attachedToTarget" and said["params"]["targetInfo"]["type"] == "iframe"

    attached = app.wait(is_frame, 10)
    check("a frame of another site can be talked to", attached)
    if attached:
        frame = json.loads(attached["said"]["message"])["params"]["sessionId"]

        # It is loaded a moment before it has a size, and all of it is at 0, 0 until then.
        def place() -> object:
            said = app.cdp("a", "Runtime.evaluate", frame, expression=f"window.b && b.offsetWidth && {middle}", returnByValue=True)
            return said.get("result", {}).get("value")

        until = time.monotonic() + 10
        while not (inside := place()) and time.monotonic() < until:
            time.sleep(0.3)
        x, y = inside or (0, 0)
        listens = "['mousemove','mousedown','click'].forEach((it) => addEventListener(it, (e) => (window.got ??= []).push([it, e.clientX, e.clientY])))"
        app.cdp("a", "Runtime.evaluate", frame, expression=listens)
        app.script("a", listens)

        # Chromium gives the mouse to the page around the frame until it has drawn the frame once.
        def has_mouse() -> bool:
            app.cdp("a", "Input.dispatchMouseEvent", type="mouseMoved", x=x + 50, y=y + 200)
            said = app.cdp("a", "Runtime.evaluate", frame, expression="!!window.got", returnByValue=True)
            return said.get("result", {}).get("value") is True

        until = time.monotonic() + 10
        while not has_mouse() and time.monotonic() < until:
            time.sleep(0.1)

        def clicks() -> object:
            for kind in ("mouseMoved", "mousePressed", "mouseReleased"):
                button = {} if kind == "mouseMoved" else {"button": "left", "clickCount": 1}
                app.cdp("a", "Input.dispatchMouseEvent", type=kind, x=x + 50, y=y + 200, **button)
            time.sleep(1)
            said = app.cdp("a", "Runtime.evaluate", frame, expression="document.title", returnByValue=True)
            return said.get("result", {}).get("value")

        titles = [clicks()]
        check(f"and a click gets there: {titles}", titles[0] == "pressed true")
        if titles[0] != "pressed true":
            titles += [clicks(), clicks()]
            got = app.cdp("a", "Runtime.evaluate", frame, expression="JSON.stringify([innerWidth, innerHeight, window.got])", returnByValue=True)
            print(f"      after more clicks at {x}, {y}: {titles}, the frame got {got}, the page {app.script('a', 'JSON.stringify([scrollY, window.got])')}")
    app.script("a", "f.remove()")
    downloads(app, home)

    check("a tab of another profile opens", app.open("b", page, "two", shown=False))
    check("profiles have cookies of their own", app.becomes("b", "document.cookie", "who=two-key"))
    check("and passwords of their own", Proxy.profiles == {"one-key", "two-key"})
    app.script("b", "window.open('/other')")
    app.cdp("b", "Runtime.evaluate", expression="window.open('/other')", userGesture=True)
    check("a new window is asked for", app.wait(lambda it: it.get("wants", {}).get("address") == f"{page}other", 5))

    forgets(app)

    kinds = [it for it in app.children() if "--type=" in it]
    check(f"its processes run: {len(kinds)}", len(kinds) >= 3)
    check("none of them without a sandbox", not any("--no-sandbox" in it for it in kinds))

    for name in ("email", "address", "cc", "p", "t"):
        app.script("a", f"document.forms[0].{name}.focus()")
        app.cdp("a", "Input.insertText", text="hunter2 misspeled example")
    app.script("a", "document.forms[0].requestSubmit()")
    app.open("c", "http://no-such-name.example/some/path", "one", shown=False)
    seen: set[str] = set()
    while time.monotonic() - began < seconds:
        seen |= {it for it in app.children() if "on_device_model" in it}
        time.sleep(3)
    log = home / ".servo/browser/chromium/chromium.log"
    text = log.read_text(errors="replace") if log.exists() else ""
    check(f"no model of Chromium's own was started: {seen}", not seen and "on_device_model" not in text)
    others = [it for it in Proxy.others if "no-such-name.example" not in it[1]]
    check(f"nothing was asked for that no page wanted: {others}", not others)

    app.say(do="close", tab="b")
    check("a tab closes", app.wait(lambda it: it.get("closed", {}).get("tab") == "b"))
    check("and the app goes on", app.script("a", "1 + 1") == 2)
    assert app.process.stdin
    app.process.stdin.close()
    check("it quits by itself", app.wait(lambda it: "stopped" in it))
    try:
        code = app.process.wait(20)
    except subprocess.TimeoutExpired:
        app.process.kill()
        code = None
    check(f"without a crash: {code}", code == 0)
    keeps_cookies(path, home, page)
    if FAILED:
        print("\nthe end of Chromium's log:\n" + text[-3000:])
        sys.exit(1)


if __name__ == "__main__":
    main()
