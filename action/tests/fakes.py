"""A GitHub, a Servo, and a workflow's surroundings for the tests of the action."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any
from unittest import mock

LIB = Path(__file__).resolve().parents[1] / "lib"
sys.path.insert(0, str(LIB))

REPOSITORY = "octo/shop"
WRITERS = {"ann": "admin", "bob": "write", "eve": "read"}


class FakeGitHub(ThreadingHTTPServer):
    """GitHub's API. `answers` maps a method and path to a body, or to a status and a body."""

    daemon_threads = True

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", 0), _Handler)
        self.answers: dict[tuple[str, str], Any] = {}
        self.asked: list[tuple[str, str, Any]] = []
        self.address = f"http://127.0.0.1:{self.server_port}"
        threading.Thread(target=self.serve_forever, args=(0.01,), daemon=True).start()

    def answer(self, method: str, path: str) -> tuple[int, Any]:
        found = self.answers.get((method, path))
        if found is None and path.startswith("collaborators/"):
            person = path.split("/")[1]
            return (200, {"permission": WRITERS[person]}) if person in WRITERS else (404, {})
        if found is None:
            return 404, {"message": "Not Found"}
        return found if isinstance(found, tuple) else (200, found)

    def posted(self, method: str, path: str) -> list[Any]:
        return [body for how, where, body in self.asked if (how, where) == (method, path)]


class _Handler(BaseHTTPRequestHandler):
    server: FakeGitHub

    def _reply(self) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(length)) if length else None
        path = self.path.removeprefix(f"/repos/{REPOSITORY}/").removeprefix("/")
        self.server.asked.append((self.command, path, body))
        status, answer = self.server.answer(self.command, path)
        data = json.dumps(answer).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_PATCH = _reply

    def log_message(self, *_: Any) -> None:
        pass


def git(folder: Path, *arguments: str) -> str:
    result = subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *arguments],
        cwd=folder,
        capture_output=True,
        text=True,
        check=True,
    )
    return result.stdout.strip()


class WorkflowTest(unittest.TestCase):
    """A test in a workflow run of `octo/shop`, with a checkout of one commit."""

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.top = Path(holder.name).resolve()
        self.workspace = self.top / "work"
        self.temp = self.top / "temp"
        self.workspace.mkdir()
        self.temp.mkdir()
        git(self.workspace, "init", "-q", "-b", "main")
        (self.workspace / "cart.py").write_text("total = 1\n")
        (self.workspace / "old.txt").write_text("old\n")
        (self.workspace / ".gitignore").write_text("*.log\n")
        git(self.workspace, "add", "-A")
        git(self.workspace, "commit", "-q", "-m", "start")
        self.commit = git(self.workspace, "rev-parse", "HEAD")

        self.github = FakeGitHub()
        self.addCleanup(self.github.server_close)
        self.addCleanup(self.github.shutdown)
        patched = mock.patch.dict(
            os.environ,
            {
                "GITHUB_API_URL": self.github.address,
                "GITHUB_GRAPHQL_URL": f"{self.github.address}/graphql",
                "GITHUB_SERVER_URL": "https://github.com",
                "GITHUB_REPOSITORY": REPOSITORY,
                "GITHUB_WORKSPACE": str(self.workspace),
                "GITHUB_SHA": self.commit,
                "GITHUB_REF_TYPE": "branch",
                "GITHUB_REF_NAME": "main",
                "GITHUB_RUN_ID": "77",
                "GITHUB_RUN_ATTEMPT": "1",
                "GITHUB_JOB": "servo",
                "GITHUB_OUTPUT": str(self.top / "output"),
                "GITHUB_STEP_SUMMARY": str(self.top / "summary"),
                "RUNNER_TEMP": str(self.temp),
                "RUNNER_ENVIRONMENT": "github-hosted",
                "IN_GITHUB_TOKEN": "ghs_job",
                "IN_WORKFLOW_TOKEN": "ghs_job",
            },
        )
        patched.start()
        self.addCleanup(patched.stop)
        for name in ("SERVO_MODEL", "GITHUB_TOKEN", "GH_TOKEN"):
            os.environ.pop(name, None)
        self.happens("workflow_dispatch", {})

    def happens(self, name: str, event: dict[str, Any], actor: str = "ann") -> None:
        path = self.top / "event.json"
        path.write_text(json.dumps(event))
        os.environ.update(
            GITHUB_EVENT_NAME=name,
            GITHUB_EVENT_PATH=str(path),
            GITHUB_ACTOR=actor,
            GITHUB_TRIGGERING_ACTOR=actor,
        )

    def given(self, **inputs: str) -> None:
        os.environ.update({f"IN_{name.upper()}": value for name, value in inputs.items()})

    def outputs(self) -> dict[str, str]:
        """The outputs, read as the runner reads them."""
        path = self.top / "output"
        lines = path.read_text().split("\n") if path.exists() else []
        found = {}
        while lines and lines[0]:
            name, end = lines.pop(0).split("<<", 1)
            at = lines.index(end)
            found[name] = "\n".join(lines[:at])
            del lines[: at + 1]
        return found


def pull(source: str = REPOSITORY, author: str = "bob", sha: str = "") -> dict[str, Any]:
    head = {"sha": sha, "ref": "fix-cart", "repo": {"full_name": source}}
    return {"number": 5, "user": {"login": author}, "head": head}
