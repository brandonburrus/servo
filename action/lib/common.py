"""What the steps of the action share: messages, GitHub's API, and Git on a hostile tree."""

from __future__ import annotations

import json
import os
import re
import secrets
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

DOCS = "https://getservo.dev/docs/use/github-action/"
SHA = re.compile(r"[0-9a-f]{40}(?:[0-9a-f]{24})?")


class ActionError(Exception):
    """A step that cannot go on. The message is shown to the person."""


class ApiError(ActionError):
    """An answer of GitHub that is not a success."""

    def __init__(self, status: int, message: str, needs: str) -> None:
        super().__init__(message)
        self.status = status
        self.needs = needs


def command_value(text: str) -> str:
    """`text` as the value of a workflow command, which ends at the line."""
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def error(text: str) -> None:
    print(f"::error::{command_value(text)}", flush=True)


def warning(text: str) -> None:
    print(f"::warning::{command_value(text)}", flush=True)


def value_of(name: str) -> str:
    """The input `name` as the action's file puts it in the environment."""
    return os.environ.get("IN_" + name.upper().replace("-", "_"), "").strip()


def set_output(name: str, value: str) -> None:
    """Give later steps `value`, whatever text it holds."""
    end = f"end-{secrets.token_hex(16)}"
    while end in value:
        end = f"end-{secrets.token_hex(16)}"
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as file:
        file.write(f"{name}<<{end}\n{value}\n{end}\n")


def event() -> dict[str, Any]:
    """What started the workflow, as GitHub describes it."""
    path = os.environ.get("GITHUB_EVENT_PATH", "")
    try:
        loaded = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as problem:
        raise ActionError(f"could not read what started this workflow: {problem}") from problem
    return loaded if isinstance(loaded, dict) else {}


class GitHub:
    """GitHub's API for one repository."""

    def __init__(self, token: str, repository: str) -> None:
        self.token = token
        self.repository = repository
        self.api = os.environ.get("GITHUB_API_URL", "https://api.github.com").rstrip("/")

    def call(self, method: str, path: str, body: dict[str, Any] | None = None) -> Any:
        """The answer to one request, for a path in the repository."""
        return self._send(method, f"{self.api}/repos/{self.repository}/{path}", body)

    def login(self) -> str:
        """The account that the token writes as."""
        address = os.environ.get("GITHUB_GRAPHQL_URL", f"{self.api}/graphql")
        answer = self._send("POST", address, {"query": "query { viewer { login } }"})
        return str(answer["data"]["viewer"]["login"])

    def _send(self, method: str, address: str, body: dict[str, Any] | None) -> Any:
        request = urllib.request.Request(
            address,
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={
                "Accept": "application/vnd.github+json",
                "Authorization": f"Bearer {self.token}",
                "Content-Type": "application/json",
                "User-Agent": "servo-action",
                "X-GitHub-Api-Version": "2022-11-28",
            },
        )
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                return json.loads(response.read() or b"null")
        except urllib.error.HTTPError as problem:
            raise ApiError(
                problem.code,
                f"GitHub answered {problem.code}: {_message(problem)}",
                problem.headers.get("X-Accepted-GitHub-Permissions", ""),
            ) from problem
        except (OSError, ValueError) as problem:
            raise ActionError(f"could not reach GitHub: {problem}") from problem


def _message(problem: urllib.error.HTTPError) -> str:
    try:
        answer = json.loads(problem.read())
        details = [
            str(entry.get("message", ""))
            for entry in answer.get("errors", [])
            if isinstance(entry, dict)
        ]
        return "; ".join(part for part in [str(answer.get("message", "")), *details] if part)
    except (ValueError, AttributeError, OSError):
        return str(problem.reason)


class Repository:
    """A Git folder of the action's own over a checkout that a model may have changed.

    A command could have set a hook, a filter, or a program in the checkout's Git config,
    and Git would start it as the job. So this never reads that config: it has its own
    folder, made before the model starts, which only borrows the checkout's objects.
    """

    def __init__(self, folder: Path, tree: Path, commit: str) -> None:
        self.folder = folder
        self.tree = tree
        self.commit = commit

    @classmethod
    def beside(cls, folder: Path, tree: Path) -> Repository:
        """One for the checkout in `tree`, in the new folder `folder`."""
        plain = {**os.environ, "GIT_CONFIG_NOSYSTEM": "1"}

        def ask(*question: str) -> str:
            result = subprocess.run(
                ["git", "-C", str(tree), "rev-parse", *question],
                capture_output=True,
                text=True,
                check=False,
                env=plain,
            )
            if result.returncode != 0:
                raise ActionError(
                    "there is no checkout. Add a step with actions/checkout before this one"
                )
            return result.stdout.strip()

        top = Path(ask("--show-toplevel"))
        if top.resolve() != tree.resolve():
            raise ActionError(f"the checkout has to be the workspace itself, not {top}")
        commit = ask("HEAD")
        if SHA.fullmatch(commit) is None:
            raise ActionError("the checkout has no commit")
        shared = Path(ask("--path-format=absolute", "--git-common-dir"))
        repository = cls(folder, tree, commit)
        repository.run(
            "init", "--quiet", "--bare", f"--object-format={ask('--show-object-format')}"
        )
        (folder / "objects/info").mkdir(parents=True, exist_ok=True)
        (folder / "objects/info/alternates").write_text(f"{shared / 'objects'}\n", encoding="utf-8")
        for name in ("shallow", "info/exclude"):
            source = shared / name
            if source.is_file():
                (folder / name).parent.mkdir(exist_ok=True)
                (folder / name).write_bytes(source.read_bytes())
        repository.run("read-tree", commit)
        return repository

    def run(
        self, *arguments: str, stdin: bytes | None = None, extra: dict[str, str] | None = None
    ) -> bytes:
        """What Git prints. `extra` adds variables, such as a login."""
        settings = {
            "core.hooksPath": os.devnull,
            "core.fsmonitor": "false",
            "core.attributesFile": os.devnull,
            "core.excludesFile": os.devnull,
            "core.quotePath": "true",
            "submodule.recurse": "false",
            "gc.auto": "0",
        }
        environment = {
            "PATH": "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin",
            "HOME": str(self.folder),
            "LC_ALL": "C",
            "GIT_DIR": str(self.folder),
            "GIT_WORK_TREE": str(self.tree),
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_TERMINAL_PROMPT": "0",
            "GIT_OPTIONAL_LOCKS": "0",
            **(extra or {}),
        }
        options = [part for name, value in settings.items() for part in ("-c", f"{name}={value}")]
        if arguments[0] == "init":
            environment.pop("GIT_WORK_TREE")
        result = subprocess.run(
            ["git", *options, *arguments],
            input=stdin,
            capture_output=True,
            check=False,
            env=environment,
            cwd=self.tree,
        )
        if result.returncode != 0:
            problem = result.stderr.decode(errors="replace").strip()
            raise ActionError(f"git {arguments[0]} failed: {problem}")
        return result.stdout


def main(step: Any) -> None:
    """Run `step`, and show what stopped it as GitHub shows an error."""
    try:
        step()
    except ActionError as problem:
        error(str(problem))
        sys.exit(1)
