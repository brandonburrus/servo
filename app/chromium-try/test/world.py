"""What is around the app in a test: a site, a proxy for each profile, and a port nobody may reach."""

import base64
import hashlib
import http.server
import select
import socket
import socketserver
import threading
import time
from urllib.parse import urlsplit

PAGE = """<!doctype html><html lang=de><meta charset=utf-8><title>The test page</title>
<link rel=dns-prefetch href="//dns-guess.example">
<link rel=preconnect href="https://preconnect.example">
<body style="font:16px system-ui;padding:24px;background:#fff;color:#111">
<h2>Chromium</h2><p>Das ist eine Seite in einer anderen Sprache, die ein Browser gern &uuml;bersetzen w&uuml;rde.
Sie hat Text, ein Formular und einen Knopf.</p>
<button id=b style="font:inherit;padding:8px 16px">Press</button> <span id=said></span>
<form><p><input id=t name=text spellcheck=true style="font:inherit;width:300px" placeholder="A field">
<p><input name=email autocomplete=email placeholder=email> <input name=address autocomplete=street-address placeholder=street>
<input name=cc autocomplete=cc-number placeholder=card>
<p><input id=p type=password name=password autocomplete=current-password placeholder=password></form>
<textarea id=a rows=4 cols=40 spellcheck=true></textarea>
<script>
window.presses = []
b.onclick = event => {
  presses.push({at: [event.screenX, event.screenY], trusted: event.isTrusted, active: navigator.userActivation.isActive})
  said.textContent = 'pressed ' + presses.length
}
const settle = work => Promise.race([work, new Promise(done => setTimeout(() => done('no answer'), 6000))])
  .catch(error => 'failed: ' + error)
window.reach = async (canary, udp) => {
  const got = {}
  const all = {
    fetch: () => fetch('/fetch').then(it => it.text()),
    canary: () => fetch(canary, {mode: 'no-cors'}).then(() => 'answered'),
    socket: () => new Promise((yes, no) => {
      const it = new WebSocket(`ws://${location.host}/socket`)
      it.onopen = () => yes('open'); it.onerror = () => no('error')
    }),
    canarySocket: () => new Promise((yes, no) => {
      const it = new WebSocket(canary.replace('http', 'ws'))
      it.onopen = () => yes('open'); it.onerror = () => no('error')
    }),
    worker: () => new Promise(yes => { new Worker('/worker.js').onmessage = it => yes(it.data) }),
    shared: () => new Promise(yes => { new SharedWorker('/shared.js').port.onmessage = it => yes(it.data) }),
    service: async () => {
      await navigator.serviceWorker.register('/service.js')
      const ready = await navigator.serviceWorker.ready
      return new Promise(yes => {
        navigator.serviceWorker.onmessage = it => yes(it.data)
        ready.active.postMessage('go')
      })
    },
    beacon: async () => navigator.sendBeacon('/beacon', 'x'),
    events: () => new Promise((yes, no) => {
      const it = new EventSource('/events'); it.onmessage = m => { it.close(); yes(m.data) }; it.onerror = () => no('error')
    }),
    transport: async () => { const it = new WebTransport(`https://${udp}/x`); await it.ready; return 'open' },
    direct: () => new Promise(async yes => {
      const seen = []
      const it = new RTCPeerConnection({iceServers: [{urls: `stun:${udp}`}, {urls: 'stun:stun.example.com:3478'}]})
      it.createDataChannel('x')
      it.onicecandidate = m => m.candidate ? seen.push(m.candidate.candidate) : yes(JSON.stringify(seen))
      await it.setLocalDescription(await it.createOffer())
    }),
  }
  await Promise.all(Object.entries(all).map(async ([name, work]) => { got[name] = await settle(work()) }))
  return JSON.stringify(got)
}
</script>"""
FILES = {
    "/worker.js": "fetch('/from-worker').then(it => it.text()).then(it => postMessage(it))",
    "/shared.js": (
        "onconnect = it => fetch('/from-shared').then(a => a.text()).then(a => it.ports[0].postMessage(a))"
    ),
    "/service.js": (
        "onmessage = it => fetch('/from-service').then(a => a.text()).then(a => it.source.postMessage(a))"
    ),
}


class Site:
    """Remembers what arrived, and from which port, so that a way around the proxy shows."""

    def __init__(self) -> None:
        site = self
        self.seen: list[tuple[str, int]] = []

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_: object) -> None:
                pass

            def answer(self, body: str, kind: str = "text/plain") -> None:
                data = body.encode()
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self) -> None:
                site.seen.append((self.path, self.client_address[1]))
                if self.path == "/socket":
                    key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
                    accept = base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()
                    self.send_response(101)
                    self.send_header("Upgrade", "websocket")
                    self.send_header("Connection", "Upgrade")
                    self.send_header("Sec-WebSocket-Accept", accept)
                    self.end_headers()
                    self.wfile.flush()
                    time.sleep(2)
                    self.close_connection = True
                elif self.path == "/events":
                    self.answer("data: hello\n\n", "text/event-stream")
                elif self.path in FILES:
                    self.answer(FILES[self.path], "text/javascript")
                elif self.path == "/":
                    self.answer(PAGE, "text/html")
                else:
                    self.answer("hello " + self.path)

            def do_POST(self) -> None:
                site.seen.append((self.path, self.client_address[1]))
                self.rfile.read(int(self.headers.get("Content-Length", 0)))
                self.answer("ok")

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()


class Datagrams:
    """A port for datagrams. Nothing of a page may arrive here, since no proxy carries them."""

    def __init__(self) -> None:
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.socket.bind(("127.0.0.1", 0))
        self.port = self.socket.getsockname()[1]
        self.seen = 0
        threading.Thread(target=self.listen, daemon=True).start()

    def listen(self) -> None:
        while True:
            self.socket.recv(4096)
            self.seen += 1


class Proxy:
    """One for the whole app. It knows a profile by its password, and lets through what is on its list."""

    def __init__(self, allow: dict[str, set[str]]) -> None:
        self.allow = allow
        self.log: list[tuple[str, str]] = []
        self.ports: set[int] = set()
        proxy = self

        class Handler(socketserver.StreamRequestHandler):
            def handle(self) -> None:
                proxy.handle(self.connection, self.rfile)

        class Server(socketserver.ThreadingTCPServer):
            daemon_threads = True

        self.server = Server(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.address = f"http://127.0.0.1:{self.port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def handle(self, client: socket.socket, read) -> None:  # noqa: ANN001
        first = read.readline().decode("latin-1").split()
        if len(first) < 2:
            return
        method, target = first[0], first[1]
        headers = []
        while (line := read.readline()) not in (b"\r\n", b"\n", b""):
            headers.append(line)
        if method == "CONNECT":
            where = target
        else:
            parts = urlsplit(target)
            where = f"{parts.hostname}:{parts.port or 80}"
        given = [it.split(b"Basic ")[-1].strip() for it in headers if it.lower().startswith(b"proxy-authorization")]
        said = base64.b64decode(given[0]).decode() if given else ""
        who = said.removeprefix("servo:").removesuffix("-password")
        if who not in self.allow:
            self.log.append(("wrong password" if given else "no password", where))
            client.sendall(
                b"HTTP/1.1 407 Who are you\r\nProxy-Authenticate: Basic realm=\"servo\"\r\n"
                b"Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
            return
        if where not in self.allow[who]:
            self.log.append((f"{who} refused", where))
            client.sendall(b"HTTP/1.1 403 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            return
        self.log.append((f"{who} passed", where))
        host, _, port = where.rpartition(":")
        try:
            up = socket.create_connection((host, int(port)), timeout=10)
        except OSError:
            client.sendall(b"HTTP/1.1 502 Gone\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            return
        self.ports.add(up.getsockname()[1])
        if method == "CONNECT":
            client.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        else:
            path = target.split(where, 1)[-1] if where in target else "/" + target.split("/", 3)[-1]
            keep = [it for it in headers if not it.lower().startswith((b"proxy-", b"connection"))]
            length = next((int(it.split(b":")[1]) for it in headers if it.lower().startswith(b"content-length")), 0)
            head = f"{method} {path} HTTP/1.1\r\n".encode() + b"".join(keep) + b"Connection: close\r\n\r\n"
            up.sendall(head + (read.read(length) if length else b""))
        with up:
            up.settimeout(None)
            while True:
                ready, _, _ = select.select([client, up], [], [], 60)
                if not ready:
                    return
                for side in ready:
                    data = side.recv(65536)
                    if not data:
                        return
                    (up if side is client else client).sendall(data)
