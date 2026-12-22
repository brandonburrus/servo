#!/usr/bin/env python3
"""Measure the TUI's first frame and its keypress-to-render from its own trace.

The surface writes one line per frame to the file `SERVO_TUI_TRACE` names, so the
latencies are the surface's own. Each line says when the frame landed on the wall
clock, which is the same clock this harness reads, so cold start is the gap
between spawning the binary and that stamp rather than the moment a poll noticed
the line: config load, the session open, the log replay, and the render are all in
it, and none of the harness's own latency is.

A keystroke is timed from the write to that same stamp: the key waits in the
terminal's buffer until the loop reads it, and that wait is part of what pressing
a key costs, so a measurement taken from the surface's own read would leave it
out. The stamp is the frame's, not the poll's, so the harness's latency after the
frame landed is not in it.

    python3 scripts/tui-bench.py [--runs N] [--binary PATH]
        [--json PATH] [--baseline PATH] [--regression PCT]

`--baseline` compares each median with a recorded JSON result and fails when it
regresses by more than `--regression` percent (20 by default), the rule in
`spec/tech/quality.md`. `--json` writes the measured result so it can be recorded
or used as a baseline later.
"""

import argparse
import fcntl
import json
import os
import pty
import re
import select
import shutil
import statistics
import struct
import subprocess
import tempfile
import termios
import time

FIELD = re.compile(r"(\w+)=(\w*)")

# The room the surface is measured in. A pty is born 0x0 unless it is told
# otherwise, and a backend drawing into 0x0 times an empty screen.
ROWS, COLS = 40, 120


def fields(line):
    return {name: value for name, value in FIELD.findall(line)}


def lines(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            return handle.read().splitlines()
    except FileNotFoundError:
        return []


def locate(binary):
    """The binary as an absolute path, or None when there is no such program.

    A name without a path separator is looked up on `PATH` first, which is where
    the child would have found it; the result is what it is executed as, so the
    file checked below is the file that runs.
    """
    found = shutil.which(binary)
    return os.path.abspath(found) if found else None


def run(binary, trace):
    """One cold start and one keystroke, both measured from their trace lines."""
    env = dict(os.environ)
    env["SERVO_TUI_TRACE"] = trace
    env["TERM"] = "xterm-256color"
    env["COLUMNS"] = str(COLS)
    env["LINES"] = str(ROWS)
    started = time.time()
    pid, fd = pty.fork()
    if pid == 0:
        # The geometry the backend reads, set before the surface is entered.
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        os.execve(binary, [binary], env)
    box = Box(pid, fd, trace)
    try:
        first = box.wait(1, time.monotonic() + 10)
        if not first:
            raise SystemExit(f"no first frame in 10s from {binary}")
        stamped = fields(first[0]).get("at_unix_us")
        if not stamped:
            raise SystemExit("the first frame carried no at_unix_us stamp")
        cold = int(stamped) / 1e6 - started
        typed = box.type(b"x")
        if not typed:
            raise SystemExit(f"the key could not be written to {binary} in 5s")
        # An idle timer frame can land before the one handling the key, so this
        # waits for the frame whose `since_input_us` says it drew the key, not for
        # any new frame, and says so when none arrives instead of reporting nothing.
        after = box.wait_until(
            lambda line: "since_input_us=" in line, len(first), time.monotonic() + 5
        )
        if not after:
            raise SystemExit(f"no frame followed a key in 5s from {binary}")
        landed = fields(after).get("at_unix_us")
        if not landed:
            raise SystemExit("the keypress frame carried no at_unix_us stamp")
        keys = round((int(landed) / 1e6 - typed) * 1e6)
        # The first ctrl-c clears the line and the second leaves at an idle
        # prompt; a surface that does not leave is killed, never waited on.
        resident = box.resident()
        box.type(b"\x03\x03")
        box.leave()
    finally:
        box.close()
    return cold, keys, resident


class Box:
    """A child on a pty whose screen is drained so it never blocks on output."""

    def __init__(self, pid, fd, trace):
        self.pid = pid
        self.fd = fd
        self.trace = trace
        self.left = False

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                ready, _, _ = select.select([self.fd], [], [], 0.01)
                if ready:
                    seen = os.read(self.fd, 65536)
                    if not seen:
                        return
                    self.answer(seen)
            except OSError:
                return

    def answer(self, seen):
        """Say what terminal this is, the way a real one would.

        The surface asks the primary device attributes question before it draws
        its first frame and waits two seconds for an answer. A pty that never
        answers is a terminal nobody has, and that wait would be counted as cold
        start; a VT100 with advanced video is what iTerm2 and Ghostty look like
        from here, so the box answers as one and the frame is timed alone.
        """
        if b"\x1b[c" in seen:
            try:
                os.write(self.fd, b"\x1b[?1;2c")
            except OSError:
                pass

    def type(self, keys):
        """Write `keys` once the child is willing to take them, and say when."""
        deadline = time.monotonic() + 5
        written = None
        while keys and time.monotonic() < deadline:
            try:
                _, ready, _ = select.select([], [self.fd], [], 0.01)
                if ready:
                    written = time.time()
                    keys = keys[os.write(self.fd, keys) :]
            except OSError:
                return written
            self.pump(0.01)
        return written

    def wait(self, want, deadline):
        """The trace lines once there are `want` of them, draining as it goes."""
        while time.monotonic() < deadline:
            written = lines(self.trace)
            if len(written) >= want:
                return written
            self.pump(0.02)
        return None

    def wait_until(self, wanted, skip, deadline):
        """The first line past `skip` that `wanted` accepts, draining as it goes."""
        while time.monotonic() < deadline:
            for line in lines(self.trace)[skip:]:
                if wanted(line):
                    return line
            self.pump(0.02)
        return None

    def resident(self):
        """The child's resident set in kibibytes while it sits at an idle prompt."""
        try:
            out = subprocess.run(
                ["ps", "-o", "rss=", "-p", str(self.pid)], capture_output=True, text=True
            ).stdout.strip()
        except OSError:
            return None
        return int(out) if out else None

    def leave(self):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if self.reaped():
                return
            self.pump(0.02)

    def reaped(self):
        """Whether the child is gone, reaping it if it is."""
        try:
            if os.waitpid(self.pid, os.WNOHANG)[0]:
                self.left = True
        except ChildProcessError:
            self.left = True
        return self.left

    def close(self):
        if not self.reaped():
            try:
                os.kill(self.pid, 9)
            except ProcessLookupError:
                pass
            # Killing is not reaping: the child stays a zombie until it is waited
            # for, and a run that leaves one behind before the next starts makes
            # the process count part of what is measured.
            self.leave()
        try:
            os.close(self.fd)
        except OSError:
            pass


def summarize(cold, keys, rss, runs):
    """The recorded result for one benchmark run, with missing samples omitted."""
    result = {"runs": runs}
    for name, values in (
        ("cold_start_ms", cold),
        ("keypress_ms", keys),
        ("idle_rss_mb", rss),
    ):
        if values:
            result[name] = {
                "median": statistics.median(values),
                "worst": max(values),
                "samples": values,
            }
    return result


def regressions(current, baseline, percent):
    """Every metric whose median grew by more than `percent` over `baseline`."""
    limit = 1 + percent / 100
    failed = []
    for name, now in current.items():
        if name in ("runs", "samples"):
            continue
        before = baseline.get(name)
        if not isinstance(now, dict) or not isinstance(before, dict):
            continue
        old = before.get("median")
        new = now.get("median")
        if not isinstance(old, (int, float)) or not isinstance(new, (int, float)):
            continue
        if old > 0 and new > old * limit:
            failed.append((name, old, new, (new / old - 1) * 100))
    return failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--binary", default="target/release/servo")
    parser.add_argument("--json", help="write the measured medians and samples to this path")
    parser.add_argument("--baseline", help="fail when a median regresses past --regression")
    parser.add_argument("--regression", type=float, default=20.0)
    args = parser.parse_args()
    if args.regression < 0:
        parser.error(f"--regression takes a non-negative percent, not {args.regression}")
    if args.runs < 1:
        # The median below has no answer for an empty sample, and no run is no
        # number of runs to report one for.
        parser.error(f"--runs takes at least one run, not {args.runs}")
    binary = locate(args.binary)
    if binary is None:
        raise SystemExit(
            f"{args.binary} is not a program: build it with `task build:release`, "
            "or point --binary at the one to measure"
        )

    cold, keys, rss = [], [], []
    for _ in range(args.runs):
        handle, path = tempfile.mkstemp(prefix="servo-agent-tui-", suffix=".trace")
        os.close(handle)
        try:
            first, pressed, resident = run(binary, path)
        finally:
            os.unlink(path)
        cold.append(first * 1000)
        if pressed is not None:
            keys.append(pressed / 1000)
        if resident is not None:
            rss.append(resident / 1024)

    result = summarize(cold, keys, rss, args.runs)
    print(
        f"cold start to first frame: {statistics.median(cold):.0f}ms median, "
        f"{max(cold):.0f}ms worst, {args.runs} runs (target 150ms p95)"
    )
    if keys:
        print(
            f"keypress to render:        {statistics.median(keys):.1f}ms median, "
            f"{max(keys):.1f}ms worst (target 16ms)"
        )
    if rss:
        print(
            f"idle resident set:         {statistics.median(rss):.0f}MB median, "
            f"{max(rss):.0f}MB worst (target 50MB)"
        )
    if args.json:
        with open(args.json, "w", encoding="utf-8") as handle:
            json.dump(result, handle, indent=2, sort_keys=True)
            handle.write("\n")
    if args.baseline:
        with open(args.baseline, encoding="utf-8") as handle:
            baseline = json.load(handle)
        failed = regressions(result, baseline, args.regression)
        if failed:
            for name, old, new, change in failed:
                print(
                    f"regression: {name} median {new:.1f} vs baseline {old:.1f} "
                    f"(+{change:.0f}%, limit {args.regression:g}%)"
                )
            raise SystemExit(1)


if __name__ == "__main__":
    main()
