"""Posts what a run made: as a comment, or as a draft pull request.

It runs no model and no code of the artifact, and treats everything in it as text that
someone else wrote.
"""

from __future__ import annotations

import base64
import hmac
import json
import os
import re
import stat
import sys
import tempfile
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))

from common import (
    DOCS,
    SHA,
    ActionError,
    ApiError,
    GitHub,
    Repository,
    event,
    main,
    set_output,
    value_of,
)
from trust import Verdict, judge

FILES = ("answer.md", "changes.patch", "result.json")
FILE_LIMIT = 10 * 1024 * 1024
TEXT_LIMIT = 60_000
# It has no width.
SPACE = "\u200b"
# Characters that turn text around, or that nobody can see.
UNSEEN = (
    "\u200b\u200c\u200d\u200e\u200f\u2060\ufeff"
    "\u2066\u2067\u2068\u2069\u202a\u202b\u202c\u202d\u202e"
)
MARK = "<!-- servo-action -->"
AUTHOR = "github-actions[bot]"
EMAIL = "41898282+github-actions[bot]@users.noreply.github.com"


def load(folder: Path) -> tuple[str, bytes, dict[str, Any]]:
    """The answer, the patch, and the result in `folder`, which may hold nothing else."""
    found = sorted(entry.name for entry in os.scandir(folder))
    if found != sorted(FILES):
        raise ActionError(f"the artifact has to hold {', '.join(FILES)} and nothing else")
    data = {}
    for name in FILES:
        details = (folder / name).lstat()
        if not stat.S_ISREG(details.st_mode) or details.st_size > FILE_LIMIT:
            raise ActionError(f"{name} in the artifact is not a plain file of at most 10 MiB")
        data[name] = (folder / name).read_bytes()
    try:
        result = json.loads(data["result.json"])
    except ValueError as problem:
        raise ActionError("result.json in the artifact is not JSON") from problem
    if not isinstance(result, dict):
        raise ActionError("result.json in the artifact is not an object")
    return data["answer.md"].decode(errors="replace"), data["changes.patch"], result


def harmless(text: str) -> str:
    """`text` as Markdown that notifies nobody, links nothing here, and shows no image or HTML.

    A space without width breaks each of them, and reads the same in text and in code.
    """
    text = "".join(c for c in text if c in "\n\t" or (c.isprintable() and c not in UNSEEN))
    for pattern in (
        r"@",
        r"<(?=[A-Za-z/!?])",
        # A character that is written as an entity becomes itself before GitHub looks for names.
        r"&(?=[#A-Za-z])",
        r"!(?=\[)",
        r"#(?=\d)",
        r"\bgh(?=-\d)",
        r"\b[0-9a-f]{3}(?=[0-9a-f]{4,61}\b)",
        r"github(?=\.com)",
    ):
        text = re.sub(pattern, f"\\g<0>{SPACE}", text, flags=re.IGNORECASE)
    return text


def body(answer: str, before: list[str], status: str) -> str:
    """What is posted: notes for whoever reviews, the answer, and where it comes from."""
    server, repository = os.environ["GITHUB_SERVER_URL"], os.environ["GITHUB_REPOSITORY"]
    run = f"{server}/{repository}/actions/runs/{os.environ['GITHUB_RUN_ID']}"
    how = "" if status == "completed" else f" It did not finish: {harmless(status[:40])}."
    end = f"\n\n---\nWritten by Servo in [this run]({run}).{how}\n{MARK}\n"
    start = "\n".join(before) + ("\n\n" if before else "")
    text = harmless(answer).strip() or "Servo gave no answer."
    room = TEXT_LIMIT - len(start) - len(end)
    if len(text) > room:
        note = "\n\n(cut here: the rest is in the artifact)"
        text = text[: room - len(note)] + note
    fences = re.findall(r"^ {0,3}(`{3,}|~{3,})", text, flags=re.MULTILINE)
    if len(fences) % 2:
        text += f"\n{fences[-1]}"
    return start + text + end


def apply(repository: Repository, patch: bytes) -> list[str]:
    """Put `patch` in the index, and return what a reviewer should look at first."""
    folder = repository.folder / "incoming.patch"
    folder.write_bytes(patch)
    try:
        repository.run("apply", "--cached", "--binary", "--whitespace=nowarn", str(folder))
    except ActionError as problem:
        first = str(problem).splitlines()[0].split("failed: ", 1)[-1]
        raise ActionError(
            f"the patch does not apply to {repository.commit[:12]}: {first}"
        ) from problem

    changed = repository.run(
        "diff-index", "--cached", "--no-renames", "-z", repository.commit
    ).split(b"\0")
    programs, hiding, owners = [], [], []
    for entry, raw in zip(changed[0::2], changed[1::2], strict=False):
        old, new = entry.decode().lstrip(":").split()[:2]
        name = raw.decode(errors="backslashreplace")
        parts = [part.lower() for part in name.split("/")]
        if parts[0] == ".github":
            raise ActionError(f"the patch changes {name}, and nothing under .github is published")
        if parts[-1] == ".gitmodules" or "160000" in (old, new):
            raise ActionError(f"the patch changes the submodule or its settings in {name}")
        if new == "120000":
            raise ActionError(f"the patch makes {name} a symbolic link")
        if new == "100755" and old != "100755":
            programs.append(name)
        if parts[-1] == ".gitattributes":
            hiding.append(name)
        if parts[-1] == "codeowners":
            owners.append(name)
    notes = [
        (programs, "can now be run as programs"),
        (hiding, "can hide files from the diff"),
        (owners, "decide who has to review"),
    ]
    return [
        f"> **Look at this first:** {', '.join(harmless(name) for name in names[:20])} {what}"
        + (f" (and {len(names) - 20} more)" if len(names) > 20 else "")
        for names, what in notes
        if names
    ]


def base_branch(github: GitHub, happened: dict[str, Any], verdict: Verdict) -> str:
    """The branch that the event belongs to."""
    if verdict.pull is not None:
        return str(verdict.pull["head"]["ref"])
    if os.environ.get("GITHUB_REF_TYPE") == "branch" and os.environ.get("GITHUB_EVENT_NAME") in (
        "push",
        "schedule",
        "workflow_dispatch",
    ):
        return os.environ["GITHUB_REF_NAME"]
    named = (happened.get("repository") or {}).get("default_branch")
    return str(named or github.call("GET", "")["default_branch"])


def branch_name() -> str:
    """The branch of a pull request, which the workflow or the run names."""
    attempt = os.environ["GITHUB_RUN_ATTEMPT"]
    # A run that is started again must not meet the branch of its first try.
    again = "" if attempt == "1" else f"-{attempt}"
    name = value_of("branch") or f"servo/{os.environ['GITHUB_RUN_ID']}{again}"
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._/-]{0,199}", name) or ".." in name or "//" in name:
        raise ActionError(f"branch: {name!r} is not a name this can use")
    if name.endswith(("/", ".", ".lock")):
        raise ActionError(f"branch: {name!r} is not a name this can use")
    return name


def remote(github: GitHub) -> tuple[str, dict[str, str]]:
    """The address of the repository, and the variables that let Git in."""
    server = os.environ["GITHUB_SERVER_URL"]
    login = base64.b64encode(f"x-access-token:{github.token}".encode()).decode()
    print(f"::add-mask::{login}", flush=True)
    return f"{server}/{github.repository}.git", {
        "GIT_CONFIG_COUNT": "1",
        "GIT_CONFIG_KEY_0": f"http.{server}/.extraheader",
        "GIT_CONFIG_VALUE_0": f"AUTHORIZATION: basic {login}",
    }


def open_pull(
    github: GitHub, repository: Repository, base: str, answer: str, patch: bytes, status: str
) -> str:
    """One commit on a new branch, and a draft pull request for it. Returns its address."""
    notes = apply(repository, patch)
    title = value_of("title") or "Changes by Servo"
    title = " ".join(title.split())[:200]
    branch = branch_name()
    identity = {
        "GIT_AUTHOR_NAME": AUTHOR,
        "GIT_AUTHOR_EMAIL": EMAIL,
        "GIT_COMMITTER_NAME": AUTHOR,
        "GIT_COMMITTER_EMAIL": EMAIL,
    }
    tree = repository.run("write-tree").decode().strip()
    commit = (
        repository.run(
            "commit-tree",
            tree,
            "-p",
            repository.commit,
            "-F",
            "-",
            stdin=title.encode(),
            extra=identity,
        )
        .decode()
        .strip()
    )
    address, access = remote(github)
    try:
        # The empty lease holds only when there is no such branch.
        repository.run(
            "push",
            "--quiet",
            f"--force-with-lease=refs/heads/{branch}:",
            address,
            f"{commit}:refs/heads/{branch}",
            extra=access,
        )
    except ActionError as problem:
        if "stale info" in str(problem):
            raise ActionError(
                f"the branch {branch} exists already, and is left as it is"
            ) from problem
        if "403" in str(problem) or "denied" in str(problem).lower():
            raise ActionError("GitHub refused the push. The job needs contents: write") from problem
        raise
    try:
        pull = github.call(
            "POST",
            "pulls",
            {
                "title": title,
                "head": branch,
                "base": base,
                "body": body(answer, notes, status),
                "draft": True,
            },
        )
    except ApiError as problem:
        hint = ""
        if "not permitted to create" in str(problem):
            hint = (
                ". Turn on “Allow GitHub Actions to create and approve pull requests” in the "
                "repository's settings, under Actions, General"
            )
        elif problem.status == 403:
            hint = ". The job needs pull-requests: write"
        raise ActionError(
            f"{str(problem).rstrip('.')}{hint}. The changes are on the branch {branch}"
        ) from problem
    return str(pull["html_url"])


def comment(github: GitHub, happened: dict[str, Any], answer: str, status: str) -> str:
    """Write the answer below what the event is about, in one comment that later runs change."""
    about = happened.get("issue") or happened.get("pull_request")
    if not isinstance(about, dict) or "number" not in about:
        raise ActionError("a comment needs an issue or a pull request that started the workflow")
    number = int(about["number"])
    text = body(answer, [], status)
    try:
        me = github.login()
        for page in range(1, 31):
            comments = github.call("GET", f"issues/{number}/comments?per_page=100&page={page}")
            for entry in comments:
                author = (entry.get("user") or {}).get("login", "")
                if author == me and str(entry.get("body", "")).rstrip().endswith(MARK):
                    changed = github.call(
                        "PATCH", f"issues/comments/{int(entry['id'])}", {"body": text}
                    )
                    return str(changed["html_url"])
            if len(comments) < 100:
                break
        return str(github.call("POST", f"issues/{number}/comments", {"body": text})["html_url"])
    except ApiError as problem:
        if problem.status == 403:
            raise ActionError(
                f"{problem}. The job needs issues: write or pull-requests: write"
            ) from problem
        raise


def publish() -> None:
    kind = value_of("as")
    if kind not in ("comment", "pull-request"):
        raise ActionError(f"as is {kind!r}, and has to be comment or pull-request")
    answer, patch, result = load(Path(value_of("folder")))
    status = str(result.get("status", "error"))
    workspace = Path(os.environ["GITHUB_WORKSPACE"])
    github = GitHub(value_of("github-token"), os.environ["GITHUB_REPOSITORY"])
    happened = event()
    sha = os.environ["GITHUB_SHA"]

    ours = value_of("own-commit")
    if ours and kind == "pull-request":
        # The same job ran the model, which could change every file of the checkout, the
        # objects of Git included. So the commit comes from GitHub again.
        if SHA.fullmatch(ours) is None:
            raise ActionError("the run names no commit")
        folder = Path(tempfile.mkdtemp(prefix="servo-git-", dir=os.environ["RUNNER_TEMP"]))
        (folder / "tree").mkdir()
        repository = Repository(folder / "git", folder / "tree", ours)
        kind_of_hash = "sha256" if len(ours) == 64 else "sha1"
        repository.run("init", "--quiet", "--bare", f"--object-format={kind_of_hash}")
        address, access = remote(github)
        repository.run("fetch", "--quiet", "--depth=1", address, ours, extra=access)
        repository.run("read-tree", ours)
    elif kind == "pull-request":
        wanted = value_of("commit") or sha
        repository = Repository.beside(
            Path(tempfile.mkdtemp(prefix="servo-git-", dir=os.environ["RUNNER_TEMP"])) / "git",
            workspace,
        )
        if repository.commit != wanted:
            raise ActionError(
                f"the checkout is at {repository.commit[:12]} and not at {wanted[:12]}. "
                "Check out the commit that Servo worked on, and name it in commit when it is "
                "not the workflow's own"
            )
        ways = ("--modified", "--deleted", "--others", "--exclude-standard")
        if repository.run("ls-files", "-z", *ways):
            raise ActionError("the checkout has changes of its own. Publish from a fresh one")
    else:
        repository = None

    verdict = judge(github, happened, repository.commit if repository else ours or sha)
    own = value_of("workflow-token")
    if not verdict.trusted and not (own and hmac.compare_digest(own, github.token)):
        raise ActionError(
            f"Someone without write access can steer this run: {verdict.reason}. "
            f"Only the workflow's own token can publish it. See {DOCS}#who-can-start-a-run"
        )

    if kind == "comment":
        address = comment(github, happened, answer, status)
    elif not patch:
        print("Servo changed nothing, so there is no pull request.", flush=True)
        return
    else:
        assert repository is not None
        address = open_pull(
            github, repository, base_branch(github, happened, verdict), answer, patch, status
        )
    set_output("url", address)
    print(f"Published: {address}", flush=True)


if __name__ == "__main__":
    main(publish)
