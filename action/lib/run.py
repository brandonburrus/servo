"""Runs one Servo task in a GitHub workflow, and hands back what came of it."""

from __future__ import annotations

import json
import os
import platform
import re
import secrets
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))

from common import (
    DOCS,
    ActionError,
    GitHub,
    Repository,
    command_value,
    error,
    event,
    main,
    set_output,
    value_of,
    warning,
)
from trust import judge

LIB = Path(__file__).resolve().parent
STATUS = {0: "completed", 2: "usage", 3: "interrupted", 4: "limit", 5: "permission", 6: "schema"}
RESULTS = ("outputs", "comment", "pull-request")
MODES = ("auto", "manual", "all")
# Servo's own name for a key that it takes from a file into its memory.
KEY = "SERVO_API_KEY"
# Where isolate.sh puts Servo's folder.
INSIDE = Path("/servo-action")
ANSWER_LIMIT = 256 * 1024
FILE_LIMIT = 10 * 1024 * 1024
TASK_LIMIT = 100 * 1024
INPUT_LIMIT = 1024 * 1024
# What Servo starts with. The rest of the job's variables goes along, because the tools of
# a project need theirs, but not what gives access to GitHub or passes values between steps.
WITHHELD = re.compile(
    r"ACTIONS_.*|IN_.*|INPUT_.*|SERVO_.*|GH_.*TOKEN|GITHUB_.*TOKEN|GITHUB_ARTIFACTS.*"
    r"|GITHUB_(ENV|PATH|OUTPUT|STATE|STEP_SUMMARY|EVENT_PATH)|RUNNER_(TEMP|TRACKING_ID)|TMPDIR"
)


class Inputs:
    """What the workflow asked for, checked before anything is installed."""

    def __init__(self) -> None:
        self.task = value_of("task")
        file = value_of("task-file")
        if bool(self.task) == bool(file):
            raise ActionError("give exactly one of task and task-file")
        if file:
            self.task = _read(file, "task-file", TASK_LIMIT).strip()
            if not self.task:
                raise ActionError(f"task-file: {file} is empty")
        if len(self.task.encode()) > TASK_LIMIT:
            raise ActionError("the task is longer than 100 KiB. Pass long text as input")
        self.text = value_of("input")
        if len(self.text.encode()) > INPUT_LIMIT:
            raise ActionError("the input is longer than 1 MiB")
        self.model = value_of("model") or os.environ.get("SERVO_MODEL", "").strip()
        self.config = value_of("config")
        self.key = value_of("api-key")
        self.base_url = value_of("base-url")
        if not self.config and not re.fullmatch(r"[A-Za-z0-9_.-]+/\S+", self.model):
            raise ActionError(
                "model has to name a provider and its model, such as anthropic/claude-sonnet-5-6"
            )
        self.result = _one_of("result", RESULTS)
        self.permissions = _one_of("permissions", MODES)
        self.allow = [line.strip() for line in value_of("allow").splitlines() if line.strip()]
        self.untrusted_too = _switch("allow-untrusted")
        self.save_session = _switch("save-session")
        if self.untrusted_too and self.result != "outputs":
            raise ActionError(f"result: {self.result} cannot be used with allow-untrusted")
        self.schema = value_of("output-schema")
        if self.schema:
            _read(self.schema, "output-schema", INPUT_LIMIT)

    def flags(self) -> list[str]:
        """The options of `servo run` that the inputs stand for."""
        flags = ["--permissions", self.permissions]
        for name in ("max-cost", "max-requests", "max-tokens", "max-time", "effort", "agent"):
            if value_of(name):
                flags += [f"--{name}", value_of(name)]
        for command in self.allow:
            flags += ["--allow", command]
        if self.schema:
            flags += ["--output-schema", self.schema]
        return flags


def _one_of(name: str, choices: tuple[str, ...]) -> str:
    value = value_of(name) or choices[0]
    if value not in choices:
        raise ActionError(f"{name} is {value!r}, and has to be one of {', '.join(choices)}")
    return value


def _switch(name: str) -> bool:
    value = value_of(name).lower() or "false"
    if value not in ("true", "false"):
        raise ActionError(f"{name} is {value!r}, and has to be true or false")
    return value == "true"


def _read(name: str, role: str, limit: int) -> str:
    """A file of the checkout, which a link may not lead out of."""
    workspace = Path(os.environ["GITHUB_WORKSPACE"]).resolve()
    path = (workspace / name).resolve()
    if workspace not in path.parents or not path.is_file():
        raise ActionError(f"{role}: there is no file {name} in the checkout")
    if path.stat().st_size > limit:
        raise ActionError(f"{role}: {name} is larger than {limit // 1024} KiB")
    try:
        return path.read_text(encoding="utf-8")
    except UnicodeDecodeError as problem:
        raise ActionError(f"{role}: {name} is not UTF-8 text") from problem


def refuse_runner(inputs: Inputs) -> None:
    """Stop on a runner where Servo could not be kept apart from the job."""
    system = platform.system()
    if system not in ("Linux", "Darwin"):
        raise ActionError("the action works on Linux and macOS runners, not on Windows")
    if inputs.untrusted_too and os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
        raise ActionError("allow-untrusted works only on runners that GitHub hosts")
    if system == "Darwin":
        return
    if os.getuid() == 0:
        raise ActionError(
            "the job runs as root, as one with container: does. Run it on the runner itself, "
            "so that Servo can work without root"
        )
    if any(os.access(folder, os.W_OK) for folder in Path.home().parents):
        raise ActionError(
            f"the home folder of the job, {Path.home()}, is in a folder that a command could change"
        )
    asked = subprocess.run(["sudo", "-n", "true"], capture_output=True, check=False)
    if asked.returncode != 0:
        raise ActionError(
            "the action needs sudo without a password, to keep Servo apart from the rest of the job"
        )


def version() -> str:
    """The version of Servo that belongs to this copy of the action."""
    own = LIB.parent / "VERSION"
    if own.is_file():
        return own.read_text(encoding="utf-8").strip()
    listed = LIB.parents[1] / "docs/versions.json"
    return str(json.loads(listed.read_text(encoding="utf-8"))["current"])


def install(folder: Path) -> None:
    """Put `servo` in `folder`."""
    folder.mkdir()
    built = os.environ.get("SERVO_ACTION_BINARY")
    if built:
        # The tests of this repository try the action with the Servo of the same commit.
        shutil.copy(built, folder / "servo")
        return
    script = LIB / "install.sh"
    if not script.is_file():
        script = LIB.parents[1] / "docs/public/install.sh"
    result = subprocess.run(
        ["sh", str(script), "--version", version(), "--dir", str(folder)],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise ActionError(
            result.stderr.strip().removeprefix("error: ") or "Servo could not be installed"
        )


def configure(inputs: Inputs, own: Path) -> None:
    """Write the user config of the run, beside Servo's home, and the key for Servo to take."""
    (own / "home").mkdir(mode=0o700)
    if inputs.key:
        with os.fdopen(os.open(own / "home/key", os.O_WRONLY | os.O_CREAT, 0o600), "w") as file:
            file.write(inputs.key)
    text = inputs.config
    if not text:
        name = inputs.model.split("/", 1)[0]
        provider = {"base_url": inputs.base_url} if inputs.base_url else {"preset": name}
        if inputs.key:
            provider["api_key_env"] = KEY
        settings: dict[str, object] = {"providers": {name: provider}}
        if platform.system() == "Linux":
            # `isolate.sh` already keeps the commands apart from the job.
            settings["sandbox"] = {"mode": "none"}
        text = json.dumps(settings)
    (own / "config.json").write_text(text, encoding="utf-8")


def environment(inputs: Inputs, own: Path) -> dict[str, str]:
    """The variables that Servo starts with."""
    kept = {name: value for name, value in os.environ.items() if WITHHELD.fullmatch(name) is None}
    kept["SERVO_HOME"] = str(own / "home")
    kept["SERVO_CONFIG"] = str(own / "config.json")
    if inputs.model:
        kept["SERVO_MODEL"] = inputs.model
    if inputs.base_url:
        kept["SERVO_BASE_URL"] = inputs.base_url
    if inputs.key:
        kept["SERVO_API_KEY_FILE"] = str(own / "home/key")
        kept["SERVO_API_KEY_ENV"] = KEY
    return kept


def runner_folders() -> list[str]:
    """The folders of the runner itself: its login, its programs, and what it keeps for the job."""
    folders = [os.environ["RUNNER_TEMP"]]
    pid = os.getppid()
    while pid > 1:
        try:
            program = Path(os.readlink(f"/proc/{pid}/exe"))
            line = Path(f"/proc/{pid}/stat").read_text(encoding="utf-8")
        except OSError:
            break
        if program.name in ("Runner.Worker", "Runner.Listener"):
            folder = program.parent.parent
            home = Path.home()
            if home in folder.parents:
                # The hosted runner keeps each version of itself in a folder of its own.
                folder = home / folder.relative_to(home).parts[0]
            folders.append(str(folder))
            return folders
        pid = int(line.rsplit(")", 1)[1].split()[1])
    warning("the folder of the runner was not found, so a command could read it")
    return folders


def apart(command: list[str], variables: dict[str, str], own: Path, plan: Path) -> list[str]:
    """`command`, kept apart from the rest of the job. On macOS Servo's sandbox does that."""
    if platform.system() != "Linux":
        return command
    pairs = [f"{name}={value}" for name, value in variables.items()]
    hidden = runner_folders()
    parts = [os.getuid(), os.getgid(), os.environ["GITHUB_WORKSPACE"], own, Path.home()]
    parts += [len(hidden), *hidden, len(pairs), *pairs, *command]
    with os.fdopen(os.open(plan, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as file:
        file.write(b"".join(str(part).encode() + b"\0" for part in parts))
    return ["sudo", "-n", "/bin/bash", str(LIB / "isolate.sh"), str(plan)]


class Log:
    """Shows the work in the job's log, and keeps the answer."""

    def __init__(self) -> None:
        self.answer = ""
        self.fits: bool | None = None

    def take(self, line: str) -> None:
        try:
            happened = json.loads(line)
        except ValueError:
            return
        if not isinstance(happened, dict):
            return
        kind = happened.get("type")
        if kind == "tool.started":
            say(f"$ {happened.get('description') or 'Run a command'}")
            for part in str(happened.get("command", "")).splitlines()[:20]:
                say(f"  {part}")
        elif kind == "tool.finished":
            seconds = float(happened.get("duration_ms") or 0) / 1000
            how = "timed out" if happened.get("timed_out") else f"exit {happened.get('exit_code')}"
            say(f"  ({how}, {seconds:.1f}s)")
        elif kind == "model.response":
            text = "".join(
                str(block.get("text", ""))
                for block in happened.get("blocks", [])
                if isinstance(block, dict) and block.get("type") == "text"
            ).strip()
            if text:
                self.answer = text
                say(text)
        elif kind == "run.result":
            self.fits = happened.get("valid") is True
            self.answer = (
                json.dumps(happened.get("value"), ensure_ascii=False)
                if self.fits
                else str(happened.get("answer") or "")
            )


PRINTING = threading.Lock()


def say(text: str) -> None:
    """A line of the log, which both streams of Servo write to."""
    with PRINTING:
        print(text, flush=True)


def carry_out(command: list[str], variables: dict[str, str], given: str) -> tuple[int, Log]:
    """Run Servo to its end. A cancelled job interrupts it."""
    log = Log()
    inside = platform.system() == "Linux"
    process = subprocess.Popen(
        command,
        # On Linux the plan holds them, since `sudo` passes none on.
        env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin"} if inside else variables,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=os.environ["GITHUB_WORKSPACE"],
    )
    assert process.stdin and process.stdout and process.stderr

    def interrupt(_signal: int, _frame: Any) -> None:
        for pid in _servo_below(process.pid) if inside else [process.pid]:
            try:
                os.kill(pid, signal.SIGINT)
            except OSError:
                continue

    for name in (signal.SIGINT, signal.SIGTERM):
        signal.signal(name, interrupt)

    def feed() -> None:
        try:
            process.stdin.write(given.encode())
            process.stdin.close()
        except OSError:
            pass

    def relay() -> None:
        for line in process.stderr:
            say(line.decode(errors="replace").rstrip())

    # What the model writes could look like a command to the runner.
    word = secrets.token_hex(24)
    print(f"::stop-commands::{word}", flush=True)
    helpers = [
        threading.Thread(target=feed, daemon=True),
        threading.Thread(target=relay, daemon=True),
    ]
    try:
        for helper in helpers:
            helper.start()
        for line in process.stdout:
            log.take(line.decode(errors="replace"))
        code = process.wait()
        helpers[1].join(timeout=5)
        process.stdout.close()
        process.stderr.close()
    finally:
        say(f"::{word}::")
    return code, log


def _servo_below(top: int) -> list[int]:
    """The first `servo` that was started from the process `top`."""
    parents: dict[int, list[tuple[int, str]]] = {}
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            line = (entry / "stat").read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        name, rest = line.split("(", 1)[1].rsplit(")", 1)
        parents.setdefault(int(rest.split()[1]), []).append((int(entry.name), name))
    waiting = [top]
    while waiting:
        for pid, name in parents.get(waiting.pop(0), []):
            if name == "servo":
                return [pid]
            waiting.append(pid)
    return []


def spent(command: list[str], variables: dict[str, str]) -> str:
    """What the run cost in USD with its agents and reviews, or nothing when a price is missing."""
    result = subprocess.run(
        command,
        env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin"}
        if platform.system() == "Linux"
        else variables,
        capture_output=True,
        text=True,
        stdin=subprocess.DEVNULL,
        check=False,
        cwd=os.environ["GITHUB_WORKSPACE"],
    )
    try:
        report = json.loads(result.stdout)
        cost = float(report["total"]["cost_usd"])
        if result.returncode != 0 or report["unpriced_requests"] or report["no_usage_requests"]:
            return ""
    except (ValueError, KeyError, TypeError):
        return ""
    return f"{cost:.4f}"


# `timeout` is not on every runner, and what runs as another user cannot be stopped from outside.
ASK_IN_TIME = (
    "import subprocess, sys\n"
    "try: sys.exit(subprocess.run(sys.argv[1:], timeout=50).returncode)\n"
    "except subprocess.TimeoutExpired: sys.exit(1)"
)


def plain_copy(source: Path, target: Path) -> Path:
    """The files below `source` without its links, which a command could have led anywhere."""
    target.mkdir()
    if source.is_symlink():
        return target
    for folder, folders, files in os.walk(source, followlinks=False):
        there = target / Path(folder).relative_to(source)
        for name in folders:
            if not Path(folder, name).is_symlink():
                (there / name).mkdir()
        for name in files:
            path = Path(folder, name)
            if stat.S_ISREG(path.lstat().st_mode):
                shutil.copyfile(path, there / name)
    return target


def cut(text: str, limit: int, note: str) -> str:
    """`text` in at most `limit` bytes, with `note` when some is left out."""
    data = text.encode()
    if len(data) <= limit:
        return text
    return data[: limit - len(note.encode())].decode(errors="ignore") + note


def nested_in(repository: Repository) -> tuple[list[str], bytes]:
    """The folders that are repositories of their own, and the index's entries of submodules."""
    entries = [
        entry
        for entry in repository.run("ls-files", "--stage", "-z").split(b"\0")
        if entry.startswith(b"160000 ")
    ]
    found = {os.fsdecode(entry.split(b"\t", 1)[1]) for entry in entries}
    top = str(repository.tree)
    for folder, folders, files in os.walk(top, followlinks=False):
        if folder != top and (".git" in folders or ".git" in files):
            found.add(os.path.relpath(folder, top))
            folders.clear()
        elif folder == top and ".git" in folders:
            folders.remove(".git")
    return sorted(found), b"".join(entry + b"\0" for entry in entries)


def patch_of(repository: Repository) -> tuple[bytes, list[str], list[str]]:
    """The changes since the commit, and what is left out: files that Git LFS keeps, and
    repositories inside this one."""
    # Git starts itself in such a folder, and reads the config there, which a command may have
    # written. So it never hears of one. What the commit has of them stays as it was.
    nested, submodules = nested_in(repository)
    if submodules:
        gone = [entry.split(b"\t", 1)[1] for entry in submodules.split(b"\0") if entry]
        repository.run(
            "update-index",
            "--force-remove",
            "-z",
            "--stdin",
            stdin=b"".join(name + b"\0" for name in gone),
        )
    wanted = [".", *(f":(exclude,literal){name}" for name in nested)]
    # Files of the commit first: one counts also when a new rule ignores it.
    repository.run("add", "--update", "--", *wanted)
    repository.run("add", "--all", "--", *wanted)
    if submodules:
        repository.run("update-index", "-z", "--index-info", stdin=submodules)
    base = repository.commit
    names = [
        name
        for name in repository.run(
            "diff-index", "--cached", "--no-renames", "--name-only", "-z", base
        ).split(b"\0")
        if name
    ]
    large: list[str] = []
    if names:
        kept = repository.run(
            "check-attr", "-z", "--stdin", "filter", stdin=b"".join(name + b"\0" for name in names)
        ).split(b"\0")
        large = [
            name.decode(errors="surrogateescape")
            for name, value in zip(kept[0::3], kept[2::3], strict=False)
            if value == b"lfs"
        ]
    for name in large:
        repository.run("reset", "--quiet", base, "--", f":(literal){name}")
    patch = repository.run(
        "diff-index",
        "--cached",
        "--patch",
        "--binary",
        "--full-index",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        base,
    )
    return patch, large, nested


def keeps_login(repository_folder: Path) -> bool:
    """Whether the checkout keeps a login that a command could push with."""
    found = subprocess.run(
        [
            "git",
            "config",
            "--local",
            "--name-only",
            "--get-regexp",
            r"^(http\..*\.extraheader|includeif\.)",
        ],
        capture_output=True,
        text=True,
        check=False,
        cwd=repository_folder,
    )
    readable = platform.system() != "Linux" or "extraheader" in found.stdout.lower()
    return bool(found.stdout.strip()) and readable


def work() -> None:
    inputs = Inputs()
    if inputs.key:
        print(f"::add-mask::{command_value(inputs.key)}", flush=True)
    refuse_runner(inputs)
    workspace = Path(os.environ["GITHUB_WORKSPACE"])
    base = Path(tempfile.mkdtemp(prefix="servo-", dir=os.environ["RUNNER_TEMP"]))
    repository = Repository.beside(base / "git", workspace)

    github = GitHub(value_of("github-token"), os.environ["GITHUB_REPOSITORY"])
    verdict = judge(github, event(), repository.commit)
    if not verdict.trusted:
        why = f"Someone without write access can steer this run: {verdict.reason}."
        if not inputs.untrusted_too:
            set_output("status", "usage")
            set_output("exit-code", "2")
            error(f"{why} The action stopped before Servo started. See {DOCS}#who-can-start-a-run")
            return
    if keeps_login(workspace):
        problem = (
            "the checkout keeps the job's token, which Servo's commands can read. "
            "Set persist-credentials: false on actions/checkout"
        )
        if not verdict.trusted:
            raise ActionError(f"{problem} to use allow-untrusted")
        warning(problem)
    if not verdict.trusted:
        warning(f"{why} It goes on because allow-untrusted is true.")
    # After the verdict, since a fork's run has no secrets, and that is not the reason to give.
    if not inputs.config and not inputs.key:
        raise ActionError(
            "api-key is empty. A secret that does not exist, or that this run may not have, "
            "is empty too"
        )

    own = base / "servo"
    own.mkdir()
    install(own / "bin")
    configure(inputs, own)
    seen = INSIDE if platform.system() == "Linux" else own
    servo = str(seen / "bin/servo")
    command = [servo, "run", "--json"]
    command += ["--trust"] if verdict.trusted else []
    command += [] if inputs.save_session else ["--no-session"]
    command += inputs.flags()
    # The task comes from standard input unless something else needs that.
    command += [inputs.task] if inputs.text else ["-"]
    if inputs.text and inputs.task.startswith("-"):
        raise ActionError("a task that comes with input cannot start with a dash")

    variables = environment(inputs, seen)
    code, log = carry_out(
        apart(command, variables, own, base / "plan"), variables, inputs.text or inputs.task
    )
    if code == 125 and platform.system() == "Linux":
        raise ActionError(
            "Servo could not be kept apart from the rest of the job, so it did not start"
        )
    status = STATUS.get(code, "error")
    # Servo removes it, unless it never came that far.
    (own / "home/key").unlink(missing_ok=True)
    usage = [sys.executable, "-I", "-c", ASK_IN_TIME, servo, "usage", "--json"]
    cost = spent(apart(usage, variables, own, base / "plan"), variables)

    try:
        patch, large, nested = patch_of(repository)
    except ActionError as problem:
        error(f"there is no patch: {problem}")
        patch, large, nested, status, code = b"", [], [], "error", code or 1
    if nested:
        warning(
            "repositories inside this one, submodules included, are left out of the patch: "
            + ", ".join(nested[:20])
        )
    if large:
        warning(f"files that Git LFS keeps are left out of the patch: {', '.join(large[:20])}")
    if len(patch) > FILE_LIMIT:
        error("the changes are larger than 10 MiB, so there is no patch")
        patch, status, code = b"", "error", code or 1

    out = base / "artifact"
    out.mkdir()
    (out / "answer.md").write_text(cut(log.answer, FILE_LIMIT, "\n"), encoding="utf-8")
    (out / "changes.patch").write_bytes(patch)
    result = {
        "version": 1,
        "status": status,
        "exit_code": code,
        "cost": cost,
        "commit": repository.commit,
        "changed": bool(patch),
    }
    (out / "result.json").write_text(json.dumps(result), encoding="utf-8")

    files = patch.count(b"\ndiff --git ") + patch.startswith(b"diff --git ")
    set_output("status", status)
    set_output("exit-code", str(code))
    set_output("cost", cost)
    set_output("changed", "true" if patch else "false")
    set_output("answer", cut(log.answer, ANSWER_LIMIT, "\n[cut here: the rest is in the artifact]"))
    names = (
        os.environ["GITHUB_RUN_ID"],
        os.environ["GITHUB_RUN_ATTEMPT"],
        os.environ["GITHUB_JOB"],
    )
    # A matrix runs one job several times in one attempt.
    set_output("artifact", f"servo-{'-'.join(names)}-{secrets.token_hex(3)}")
    set_output("folder", str(out))
    set_output("commit", repository.commit)
    if inputs.save_session:
        warning(
            "the saved session holds what Servo read, and anyone who can read this repository "
            "can download it"
        )
        set_output("sessions", str(plain_copy(own / "home/sessions", base / "sessions")))
    summarize(status, cost, files, log.answer)


def summarize(status: str, cost: str, files: int, answer: str) -> None:
    """The job's summary, with the answer as plain text."""
    shown = cut(answer, 64 * 1024, "\n[cut here]")
    fence = "`" * max(3, 1 + max((len(run) for run in re.findall(r"`+", shown)), default=0))
    lines = [
        "### Servo",
        "",
        "| Status | Cost | Files changed |",
        "|---|---|---|",
        f"| {status} | {f'${cost}' if cost else 'not known'} | {files} |",
        "",
    ]
    if shown:
        lines += [f"{fence}text", shown, fence, ""]
    with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as file:
        file.write("\n".join(lines))


if __name__ == "__main__":
    main(work)
