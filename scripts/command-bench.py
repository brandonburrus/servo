#!/usr/bin/env python3
"""Measure what Servo adds to the commands a model runs, in one session of the real binary.

A model endpoint inside this script has the session make `--calls` bash calls that each
run `true`, and then one that times a hosted command from inside the session's shell.

`bash` is a whole call that does nothing: from its `tool.started` event to its
`tool.finished`, as the session's log dates them, to the millisecond. The executor that
starts the shell is in it, and the model is not.

`hosted` is `job list` in a session with no jobs, `--calls` times: from starting the
command's shim to its exit, so the shim, the session's socket, and the plugin's answer are
in it. `process` is the same for `/usr/bin/true`, which is what starting any program costs.

    python3 scripts/command-bench.py [--calls N] [--binary PATH] [--executor ID]
        [--json PATH]

The session has a home and a project of its own, so it reads no settings and stores no
session of the person who measures. It runs under the executor that is the default on this
system unless `--executor` names another. Every measure has a median, a p95 (nearest rank)
and a worst. The targets are in `spec/tech/quality.md`.
"""

import argparse
import datetime
import importlib
import json
import shlex
import sys

tui = importlib.import_module("tui-bench")

# A hosted command that every build has, and that has nothing to do here.
HOSTED = ["job", "list"]

# What the session's shell runs to time `argv`, one start after another.
TIMER = """
import json, subprocess, sys, time
calls, *argv = sys.argv[1:]
taken = []
for _ in range(int(calls) + 1):
    began = time.perf_counter()
    subprocess.run(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, check=True)
    taken.append(round((time.perf_counter() - began) * 1000, 2))
# The first one finds nothing in the caches.
print(json.dumps(taken[1:], separators=(",", ":")))
"""


def timed(calls, argv):
    """The command that prints how many milliseconds each of `calls` runs of `argv` took."""
    return shlex.join([sys.executable, "-c", TIMER, str(calls), *argv])


class Caller(tui.Model):
    """A model that has the session run `commands`, one call after another."""

    def __init__(self, commands):
        super().__init__(0)
        self.commands = commands
        self.next = None

    def reply_to(self, request):
        done = sum(message.get("role") == "tool" for message in request.get("messages", []))
        if not request.get("tools") or done == len(self.commands):
            return "", None, False
        self.next = self.commands[done]
        return "", "run", False

    def command(self):
        return self.next


def milliseconds(event):
    """When `event` was recorded."""
    stamp = event["ts"].replace("Z", "+00:00")
    return datetime.datetime.fromisoformat(stamp).timestamp() * 1000


def calls_of(events):
    """What each bash call in `events` printed and the milliseconds it took, in order."""
    started, finished = {}, []
    for event in events:
        if event["type"] == "tool.started":
            started[event["call_id"]] = milliseconds(event)
        elif event["type"] == "tool.finished":
            if event["exit_code"] != 0:
                raise SystemExit(f"a command failed: {event['output_inline'].strip()}")
            taken = milliseconds(event) - started[event["call_id"]]
            finished.append((event["output_inline"], taken))
    return finished


def measure(binary, calls, executor=None):
    """The executor of one session, and the samples of each measure in milliseconds."""
    # The first call finds nothing in the caches, so it is made and not counted.
    commands = ["true"] * (calls + 1) + [timed(calls, HOSTED), timed(calls, ["/usr/bin/true"])]
    chosen = ["-c", f"sandbox.mode={executor}"] if executor else []
    with tui.bare_project() as (home, project), Caller(commands) as model:
        env = tui.isolated(home, model.base_url())
        run = [binary, *chosen, "run", "--permissions", "all", "--json", "measure"]
        said = tui.output(run, project, env)
    events = [json.loads(line) for line in said.splitlines()]
    finished = calls_of(events)
    if len(finished) != len(commands):
        raise SystemExit(f"the session made {len(finished)} of {len(commands)} calls")
    *plain, (hosted, _), (process, _) = finished
    samples = {
        "bash_ms": [taken for _, taken in plain[1:]],
        "hosted_ms": json.loads(hosted),
        "process_ms": json.loads(process),
    }
    return events[0]["executor"], samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--calls", type=int, default=200)
    parser.add_argument("--binary", default="target/dist/servo")
    parser.add_argument("--executor", metavar="ID", help="what runs the commands, such as none")
    parser.add_argument("--json", help="write the measured medians and samples to this path")
    args = parser.parse_args()
    if args.calls < 1:
        parser.error(f"--calls takes at least one call, not {args.calls}")
    binary = tui.locate(args.binary)
    if binary is None:
        raise SystemExit(f"{args.binary} is not a program: build it with `task build:release`")

    executor, samples = measure(binary, args.calls, args.executor)
    result = {"calls": args.calls, "executor": executor}
    result |= {name: tui.metric(values) for name, values in samples.items()}
    print(f"{args.calls} calls under the executor {executor}:")
    print(f"bash call of `true`:       {tui.spread(result['bash_ms'], 0)} (target 20ms p95)")
    hosted = f"hosted `{shlex.join(HOSTED)}`:"
    print(f"{hosted:<26} {tui.spread(result['hosted_ms'], 1)} (target 15ms p95)")
    print(f"starting /usr/bin/true:    {tui.spread(result['process_ms'], 1)}")
    if args.json:
        with open(args.json, "w", encoding="utf-8") as handle:
            json.dump(result, handle, indent=2, sort_keys=True)
            handle.write("\n")


if __name__ == "__main__":
    main()
