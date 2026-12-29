#!/usr/bin/env python3
"""Measure forking a session in a large repository, recording a turn there, and taking a
fork's work back, with the real binary.

The repository is generated: `--files` tracked files of a few kilobytes, all older than its
index. Every run is a new session in it, whose one turn changes 20 files, and goes like this:

`snapshot` is what the session records at the end of the turn, for a fork that starts there.
It runs in the background, from the `turn.finished` event in the session's log to the last
write of `turns.json`.

`fork` is `servo session fork`, whole, with those 20 files uncommitted, and `worktree` is a
plain `git worktree add` of the same commit right before it. The target is for what the
fork takes beyond that, `beyond`, which is the difference of the two in each run.

`take` is `servo session take --yes`, whole, after 100 files changed in the fork.

    python3 scripts/fork-bench.py [--runs N] [--files N] [--binary PATH]
        [--executor ID] [--json PATH]

The sessions have a home of their own, so they read no settings and store nothing of the
person who measures. They run under the executor that is the default on this system
unless `--executor` names another. Every measure has a median, a p95 (nearest rank, so
the worst of fewer than twenty runs) and a worst. The targets are in `spec/tech/fork-worktrees.md`.
"""

import argparse
import datetime
import importlib
import json
import os
import shlex
import statistics
import sys
import tempfile
import time

tui = importlib.import_module("tui-bench")

# How many files the turn changes, and how many the fork does.
IN_TURN, IN_FORK = 20, 100

# How many files a folder of the repository has.
IN_FOLDER = 20

# The targets, in milliseconds, for the medians on macOS.
TARGETS = {"beyond_ms": 700, "snapshot_ms": 300, "take_ms": 850}

# Changes the files named after it, as an edit does.
EDIT = "import sys\nfor path in sys.argv[1:]:\n    open(path, 'a').write('changed\\n')\n"


class Editor(tui.Model):
    """A model that has the session change `paths` in its one turn."""

    def __init__(self, paths):
        super().__init__(0)
        self.paths = paths

    def command(self):
        return shlex.join([sys.executable, "-c", EDIT, *self.paths])


def name_of(number):
    folder = number // IN_FOLDER
    return f"part-{folder // 25}/module-{folder}/file-{number}.txt"


def generate(root, files):
    """A git repository at `root` with `files` tracked files, none as new as its index."""
    long_ago = time.time() - 24 * 60 * 60
    for number in range(files):
        path = os.path.join(root, name_of(number))
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as handle:
            handle.writelines(f"line {line} of file {number}\n" for line in range(150))
        os.utime(path, (long_ago, long_ago))
    git(root, "init", "--quiet")
    git(root, "add", "--all")
    git(root, "commit", "--quiet", "--message", "start")


def git(root, *arguments):
    return tui.output(["git", *arguments], root, tui.GIT)


def timed(command, cwd, env):
    """What `command` printed, and the milliseconds it took."""
    began = time.perf_counter()
    said = tui.output(command, cwd, env)
    return said, (time.perf_counter() - began) * 1000


def worktrees(root):
    """The worktrees of the repository at `root` besides its own checkout."""
    listed = git(root, "worktree", "list", "--porcelain", "-z").split("\0")
    prefix = "worktree "
    return [line.removeprefix(prefix) for line in listed if line.startswith(prefix)][1:]


def snapshot_ms(home, session, events, seconds=20):
    """The milliseconds from the end of the turn in `events` until its files were recorded."""
    [ended] = [event for event in events if event["type"] == "turn.finished"]
    stamp = datetime.datetime.fromisoformat(ended["ts"].replace("Z", "+00:00")).timestamp()
    record = os.path.join(home, "sessions", session, "plugins", "worktree", "turns.json")
    deadline = time.monotonic() + seconds
    while not os.path.exists(record):
        if time.monotonic() > deadline:
            raise SystemExit(f"the turn was not recorded in {seconds}s: there is no {record}")
        time.sleep(0.02)
    with open(record, encoding="utf-8") as handle:
        [turn] = json.load(handle)["turns"]
    if "kept" not in turn["files"]:
        raise SystemExit(f"the files of the turn were not recorded: {turn['files']}")
    return os.stat(record).st_mtime_ns / 1e6 - stamp * 1000


def one(servo, root, env, files):
    """One session, its fork and what is taken back: the milliseconds of each measure."""
    # Spread over the repository, as an edit across a project is.
    changed = [name_of(number * files // IN_TURN) for number in range(IN_TURN)]
    forked = [name_of(number * files // IN_FORK + 1) for number in range(IN_FORK)]
    with Editor(changed) as model:
        env = env | {"SERVO_BASE_URL": model.base_url()}
        said = tui.output([*servo, "run", "--permissions", "all", "--json", tui.PROMPT], root, env)
    events = [json.loads(line) for line in said.splitlines()]
    session = events[0]["session_id"]
    taken = {"snapshot_ms": snapshot_ms(env["SERVO_HOME"], session, events)}
    expect(root, changed)

    plain = os.path.join(os.path.dirname(root), "plain")
    add = ["git", "worktree", "add", "--quiet", "--detach", plain]
    _, taken["worktree_ms"] = timed(add, root, tui.GIT)
    git(root, "worktree", "remove", "--force", plain)

    _, taken["fork_ms"] = timed([*servo, "session", "fork", session], root, env)
    taken["beyond_ms"] = taken["fork_ms"] - taken["worktree_ms"]
    [worktree] = worktrees(root)
    tui.output([sys.executable, "-c", EDIT, *forked], worktree, env)

    fork = fork_of(env["SERVO_HOME"], session)
    _, taken["take_ms"] = timed([*servo, "session", "take", fork, "--yes"], root, env)
    expect(root, changed + forked)

    tui.end_sessions(servo[0], env)
    git(root, "worktree", "remove", "--force", worktree)
    git(root, "reset", "--quiet", "--hard")
    return taken


def fork_of(home, source):
    """The session that was forked from `source`."""
    sessions = os.path.join(home, "sessions")
    for name in os.listdir(sessions):
        try:
            with open(os.path.join(sessions, name, "meta.json"), encoding="utf-8") as handle:
                origin = json.load(handle).get("forked_from")
        except (FileNotFoundError, NotADirectoryError):
            continue
        if origin and origin["session_id"] == source:
            return name
    raise SystemExit(f"no fork of {source} is stored")


def expect(root, changed):
    """End the benchmark unless exactly `changed` differ in the checkout at `root`."""
    listed = git(root, "ls-files", "-z", "--modified", "--others").split("\0")[:-1]
    if sorted(listed) != sorted(changed):
        raise SystemExit(f"{len(listed)} files are changed in {root}, not {len(changed)}")


def measure(binary, runs, files, executor=None):
    """The samples of every measure, in milliseconds."""
    servo = [binary, *(["-c", f"sandbox.mode={executor}"] if executor else [])]
    with tempfile.TemporaryDirectory(prefix="servo-agent-fork-") as scratch:
        # The sandbox names real paths, and a temporary folder can be behind a link.
        scratch = os.path.realpath(scratch)
        home, root = os.path.join(scratch, "home"), os.path.join(scratch, "project")
        for directory in (home, root):
            os.mkdir(directory)
        generate(root, files)
        env = tui.isolated(home)
        tui.output([binary, "trust", "grant"], root, env)
        try:
            # The first start in a home copies the program there, so it is not counted.
            taken = [one(servo, root, env, files) for _ in range(runs + 1)][1:]
        finally:
            tui.end_sessions(binary, env)
    return {name: [run[name] for run in taken] for name in taken[0]}


def summarize(samples):
    """The median, p95, worst and samples of every measure."""
    return {
        name: {
            "median": statistics.median(values),
            "p95": tui.p95(values),
            "worst": max(values),
            "samples": values,
        }
        for name, values in samples.items()
    }


def report(result):
    """The lines that say what was measured."""
    lines = [f"{result['runs']} runs in a repository of {result['files']} files:"]
    for name, what in (
        ("worktree_ms", "git worktree add"),
        ("fork_ms", "fork, whole"),
        ("beyond_ms", "fork beyond the worktree"),
        ("snapshot_ms", f"recording a turn, {IN_TURN} files"),
        ("take_ms", f"taking {IN_FORK} files"),
    ):
        target = f" (target {TARGETS[name]}ms median)" if name in TARGETS else ""
        lines.append(f"{what + ':':<29} {tui.spread(result[name], 0)}{target}")
    return lines


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=20)
    parser.add_argument("--files", type=int, default=10_000)
    parser.add_argument("--binary", default="target/dist/servo")
    parser.add_argument("--executor", metavar="ID", help="what runs the commands, such as none")
    parser.add_argument("--json", help="write the measured medians and samples to this path")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error(f"--runs takes at least one run, not {args.runs}")
    if args.files < 2 * IN_FORK:
        parser.error(f"--files takes at least {2 * IN_FORK} files, not {args.files}")
    binary = tui.locate(args.binary)
    if binary is None:
        raise SystemExit(f"{args.binary} is not a program: build it with `task build:release`")

    result = {"runs": args.runs, "files": args.files}
    result |= summarize(measure(binary, args.runs, args.files, args.executor))
    print("\n".join(report(result)))
    if args.json:
        with open(args.json, "w", encoding="utf-8") as handle:
            json.dump(result, handle, indent=2, sort_keys=True)
            handle.write("\n")


if __name__ == "__main__":
    main()
