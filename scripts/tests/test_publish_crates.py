"""Runs scripts/publish-crates.sh against a stand-in for cargo and a local index."""

from __future__ import annotations

import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "publish-crates.sh"

# Records each call. `publish` adds the version to the index, or fails as told.
FAKE_CARGO = """#!{python}
import json, os, pathlib, sys

state = pathlib.Path(os.environ["FAKE_STATE"])
arguments = sys.argv[1:]
if arguments[0] == "metadata":
    print((state / "metadata.json").read_text())
    raise SystemExit
with (state / "calls").open("a") as calls:
    calls.write(" ".join(arguments) + "\\n")
broken = state / "broken"
if arguments[0] == "check" and broken.exists() and broken.read_text() == arguments[-1]:
    raise SystemExit(101)
if arguments[0] == "publish":
    failures = state / "failures"
    left = failures.read_text().splitlines() if failures.exists() else []
    if left:
        failures.write_text("\\n".join(left[1:]))
        print(left[0], file=sys.stderr)
        raise SystemExit(101)
    index = state / "index" / arguments[arguments.index("-p") + 1]
    with index.open("a") as versions:
        versions.write(json.dumps({{"vers": "0.2.0"}}, separators=(",", ":")) + "\\n")
"""


def package(name: str, dependencies: list[str], publish: list[str] | None) -> dict[str, Any]:
    return {
        "id": name,
        "name": name,
        "version": "0.2.0",
        "publish": publish,
        "source": None,
        "manifest_path": f"/work/{name}/Cargo.toml",
        "dependencies": [
            {"name": other, "path": f"/work/{other}", "source": None, "kind": None, "req": "*"}
            for other in dependencies
        ],
    }


class PublishCrates(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.state = Path(scratch.name)
        self.index = self.state / "index"
        self.index.mkdir()
        packages = [
            package("alpha-cli", ["alpha-sdk"], None),
            package("alpha-sdk", [], None),
            package("alpha-tests", ["alpha-cli"], []),
        ]
        metadata = {
            "packages": packages,
            "workspace_members": [entry["id"] for entry in packages],
            "workspace_root": "/work",
            "target_directory": str(self.state),
        }
        (self.state / "metadata.json").write_text(json.dumps(metadata))
        tools = self.state / "tools"
        tools.mkdir()
        cargo = tools / "cargo"
        cargo.write_text(FAKE_CARGO.format(python=sys.executable))
        cargo.chmod(0o755)

        index = self.index

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                crates = {file.name: file.read_bytes() for file in index.iterdir()}
                versions = crates.get(self.path.rsplit("/", 1)[1])
                self.send_response(404 if versions is None else 200)
                self.end_headers()
                self.wfile.write(versions or b"")

            def log_message(self, *_: object) -> None:
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.environment = {
            **os.environ,
            "PATH": f"{tools}:{os.environ['PATH']}",
            "FAKE_STATE": str(self.state),
            "CRATES_IO_INDEX_URL": f"http://127.0.0.1:{server.server_port}",
            "CRATES_IO_INDEX_POLL": "0",
            "CRATES_IO_RATE_LIMIT_WAIT": "0",
            "no_proxy": "127.0.0.1",
        }

    def known(self, *crates: str, version: str = "0.1.0") -> None:
        for crate in crates:
            (self.index / crate).write_text(f'{{"vers":"{version}"}}\n')

    def run_script(self, *arguments: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(SCRIPT), *arguments],
            cwd=ROOT,
            env=self.environment,
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )

    def pack(self, *crates: str) -> None:
        """What `cargo package` writes, which the stand-in does not."""
        (self.state / "package").mkdir()
        for crate in crates:
            with tarfile.open(self.state / "package" / f"{crate}-0.2.0.crate", "w:gz") as archive:
                member = tarfile.TarInfo(f"{crate}-0.2.0/Cargo.toml")
                archive.addfile(member, io.BytesIO())

    def calls(self, verb: str) -> list[str]:
        calls = self.state / "calls"
        lines = calls.read_text().splitlines() if calls.exists() else []
        return [line for line in lines if line.startswith(verb)]

    def test_ci_publishes_in_order_without_compiling(self) -> None:
        self.known("alpha-sdk", "alpha-cli")
        result = self.run_script("--ci")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.calls("package"),
            ["package --workspace --locked --no-verify --exclude alpha-tests"],
        )
        self.assertEqual(
            self.calls("publish"),
            [
                "publish --locked --no-verify -p alpha-sdk",
                "publish --locked --no-verify -p alpha-cli",
            ],
        )

    def test_a_second_run_goes_on_at_the_first_missing_crate(self) -> None:
        self.known("alpha-sdk", "alpha-cli")
        (self.state / "failures").write_text("the network went away")
        self.assertNotEqual(self.run_script("--ci").returncode, 0)
        self.known("alpha-sdk", version="0.2.0")
        (self.state / "calls").unlink()
        result = self.run_script("--ci")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("alpha-sdk 0.2.0 is already published", result.stdout)
        self.assertEqual(self.calls("publish"), ["publish --locked --no-verify -p alpha-cli"])

    def test_a_crate_that_crates_io_does_not_know_stops_before_any_upload(self) -> None:
        self.known("alpha-sdk")
        for mode in ("--ci", "--preflight"):
            with self.subTest(mode):
                result = self.run_script(mode)
                self.assertEqual(result.returncode, 1)
                self.assertIn("no crate named: alpha-cli", result.stderr)
                self.assertEqual(self.calls("p"), [])

    def test_the_preflight_checks_each_package_and_uploads_nothing(self) -> None:
        self.known("alpha-sdk", "alpha-cli")
        self.pack("alpha-sdk", "alpha-cli")
        result = self.run_script("--preflight")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            self.calls("p"), ["package --workspace --locked --no-verify --exclude alpha-tests"]
        )
        self.assertEqual(
            self.calls("check"),
            ["check --quiet --package alpha-sdk", "check --quiet --package alpha-cli"],
        )
        workspace = (self.state / "check-packages" / "Cargo.toml").read_text()
        self.assertIn('members = ["alpha-sdk-0.2.0", "alpha-cli-0.2.0"]', workspace)
        self.assertIn('alpha-sdk = { path = "alpha-sdk-0.2.0" }', workspace)

    def test_machines_share_the_packages(self) -> None:
        self.known("alpha-sdk", "alpha-cli")
        self.pack("alpha-sdk", "alpha-cli")
        self.assertEqual(self.run_script("--preflight", "1/2").returncode, 0)
        self.assertEqual(self.calls("check"), ["check --quiet --package alpha-sdk"])
        self.assertEqual(self.run_script("--preflight", "2/2").returncode, 0)
        self.assertEqual(self.calls("check")[1:], ["check --quiet --package alpha-cli"])
        self.assertEqual(self.run_script("--preflight", "3/2").returncode, 1)

    def test_a_package_that_is_missing_or_does_not_compile_fails(self) -> None:
        self.known("alpha-sdk", "alpha-cli")
        self.pack("alpha-sdk")
        result = self.run_script("--preflight")
        self.assertEqual(result.returncode, 1)
        self.assertIn("alpha-cli-0.2.0.crate is missing", result.stderr)
        (self.state / "package" / "alpha-sdk-0.2.0.crate").unlink()
        (self.state / "package").rmdir()
        self.pack("alpha-sdk", "alpha-cli")
        (self.state / "broken").write_text("alpha-sdk")
        result = self.run_script("--preflight")
        self.assertEqual(result.returncode, 1)
        self.assertIn("from their package: alpha-sdk\n", result.stderr)

    def test_it_waits_when_versions_come_too_fast(self) -> None:
        self.known("alpha-sdk", "alpha-cli")
        (self.state / "failures").write_text("status 429 Too Many Requests\nstatus 429")
        result = self.run_script("--ci")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.calls("publish")), 4)

    def test_another_failure_stops_at_once(self) -> None:
        self.known("alpha-sdk", "alpha-cli")
        for failure in ("status 403 Forbidden", "error at line 1429 of 4290"):
            with self.subTest(failure=failure):
                (self.state / "failures").write_text(failure)
                before = len(self.calls("publish"))
                self.assertNotEqual(self.run_script("--ci").returncode, 0)
                self.assertEqual(len(self.calls("publish")) - before, 1)


if __name__ == "__main__":
    unittest.main()
