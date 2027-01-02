"""Try the program that updates the package, as root, against a stand-in for the releases on GitHub.

    sudo python3 test/update.py

It installs and removes a small package by the name of the app's, so it is for a machine without the app.
"""

import hashlib
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

NAME = "servo-agent-app"
UPDATE = Path(__file__).resolve().parents[1] / "linux/update"
ARCHITECTURE = subprocess.run(["dpkg", "--print-architecture"], capture_output=True, text=True, check=True).stdout.strip()


def package(at, version, name=NAME):
    root = Path(at, f"{name}-{version}")
    (root / "DEBIAN").mkdir(parents=True)
    about = f"Package: {name}\nVersion: {version}\nArchitecture: {ARCHITECTURE}\nMaintainer: Test\nDescription: A test\n"
    (root / "DEBIAN/control").write_text(about)
    file = Path(at, f"{name}-{version}.deb")
    subprocess.run(["dpkg-deb", "--root-owner-group", "--build", root, file], check=True, capture_output=True)
    return file.read_bytes()


class Releases(BaseHTTPRequestHandler):
    pages = {}

    def do_GET(self):
        code, said = self.pages.get(self.path, (404, b""))
        self.send_response(code)
        if code == 302:
            self.send_header("Location", said)
            said = b""
        self.send_header("Content-Length", str(len(said)))
        self.end_headers()
        if self.command == "GET":
            self.wfile.write(said)

    do_HEAD = do_GET

    def log_message(self, *_):
        pass


def there():
    asked = ["dpkg-query", "--show", "--showformat", "${Version}", NAME]
    return subprocess.run(asked, capture_output=True, text=True).stdout


def main():
    if there():
        sys.exit("the app is installed here")
    server = ThreadingHTTPServer(("127.0.0.1", 0), Releases)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}/servo"

    def release(version, file, sums=None):
        name = f"{NAME}_{version}_{ARCHITECTURE}.deb"
        sums = sums or f"{hashlib.sha256(file).hexdigest()}  {name}\n"
        at = f"/servo/releases/download/v{version}"
        Releases.pages = {
            "/servo/releases/latest": (302, f"{base}/releases/tag/v{version}"),
            f"{at}/SHA256SUMS": (200, sums.encode()),
            f"{at}/{name}": (302, f"{base}/file"),
            "/servo/file": (200, file),
        }

    with tempfile.TemporaryDirectory() as at:
        # The real one asks GitHub alone, and no setting changes that.
        text = UPDATE.read_text()
        for line, other in (("REPOSITORY=https://github.com/brandonburrus/servo", f"REPOSITORY={base}"), ("PROTOCOL=https", "PROTOCOL=http")):
            assert text.count(f"\n{line}\n") == 1
            text = text.replace(f"\n{line}\n", f"\n{other}\n")
        update = Path(at, "update")
        update.write_text(text)
        update.chmod(0o755)

        def says(words, version, *args, code=1, program=(update,), **env):
            ran = subprocess.run([*program, *args], capture_output=True, text=True, env={"PATH": "/usr/bin:/bin", **env})
            assert ran.returncode == code and words in ran.stdout + ran.stderr, (words, ran)
            assert there() == version, (words, there())
            assert not list(Path("/var/cache").glob(f"{NAME}.*")), "a download is left"

        old, new = package(at, "1.0.0~rc.1"), package(at, "1.0.0")
        Path(at, "old.deb").write_bytes(old)
        subprocess.run(["dpkg", "--install", Path(at, "old.deb")], check=True, capture_output=True)
        try:
            is_now = "1.0.0~rc.1"
            release("1.0.0", new)
            says("takes no argument", is_now, "9.9.9")
            Path(at).chmod(0o755)
            says("needs the administrator", is_now, program=("setpriv", "--reuid=65534", "--regid=65534", "--clear-groups", update))
            release("1.0.0", new, sums=f"{'0' * 64}  {NAME}_1.0.0_{ARCHITECTURE}.deb\n")
            says("does not match", is_now)
            release("1.0.0", new, sums=f"{hashlib.sha256(new).hexdigest()}  another.deb\n")
            says("no package for this computer", is_now)
            release("1.0.0", package(at, "0.9.0"))
            says("holds another package", is_now)
            release("1.0.0", package(at, "1.0.0", "other"))
            says("holds another package", is_now)
            release("1.0.0", new)
            file = f"/servo/releases/download/v1.0.0/{NAME}_1.0.0_{ARCHITECTURE}.deb"
            Releases.pages[file] = (302, f"{base.replace('127.0.0.1', 'localhost')}/file")
            says("another site", is_now)
            Releases.pages[file] = (500, b"")
            says("answered 500", is_now)
            Releases.pages["/servo/releases/latest"] = (302, "https://example.com/servo/releases/tag/v1.0.0")
            says("did not name", is_now)
            release("0.9.0", package(at, "0.9.0", "older"))
            says("is the newest", is_now, code=0)

            release("1.0.0", new)
            # None of these is the program's to follow.
            Path(at, "bad").write_text("echo taken; exit 3\n")
            bad = {"BASH_ENV": f"{at}/bad", "https_proxy": "http://127.0.0.1:1", "http_proxy": "http://127.0.0.1:1", "REPOSITORY": "https://example.com"}
            says("was updated to 1.0.0", "1.0.0", code=0, **bad)
            says("is the newest", "1.0.0", code=0)
        finally:
            subprocess.run(["dpkg", "--purge", NAME], check=True, capture_output=True)
    print("the program that updates the package installs a newer release of it, and nothing else")


if __name__ == "__main__":
    main()
