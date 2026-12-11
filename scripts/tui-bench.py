#!/usr/bin/env python3
"""Measure the TUI's first frame and its keypress-to-render from its own trace.

The surface writes one line per frame to the file `SERVO_TUI_TRACE` names, so the
latencies are the surface's own. Each line says when the frame landed on the wall
clock, which is the same clock this harness reads, so cold start is the gap
between spawning the binary and that stamp rather than the moment a poll noticed
the line: config load, the session open, the log replay, and the render are all in
it, and none of the harness's own latency is.

    python3 scripts/tui-bench.py [--runs N] [--binary PATH]
"""

import argparse
import fcntl
import os
import pty
import select
import re
import statistics
import struct
import subprocess
import sys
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
        with open(path, "r", encoding="utf-8", errors="replace") as handle:
            return handle.read().splitlines()
    except FileNotFoundError:
        return []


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
        os.execvpe(binary, [binary], env)
    box = Box(pid, fd, trace)
    try:
        first = box.wait(1, time.monotonic() + 10)
        if not first:
            raise SystemExit(f"no first frame in 10s from {binary}")
        stamped = fields(first[0]).get("at_unix_us")
        if not stamped:
            raise SystemExit("the first frame carried no at_unix_us stamp")
        cold = int(stamped) / 1e6 - started
        box.type(b"x")
        # An idle timer frame can land before the one handling the key, so this
        # waits for a frame that says how long the key waited, not for any new
        # frame, and says so when none arrives instead of reporting nothing.
        after = box.wait_until(
            lambda line: "since_input_us=" in line, len(first), time.monotonic() + 5)
        if not after:
            raise SystemExit(f"no frame carried since_input_us after a key in 5s from {binary}")
        keys = fields(after).get("since_input_us")
        # The first ctrl-c clears the line and the second leaves at an idle
        # prompt; a surface that does not leave is killed, never waited on.
        resident = box.resident()
        box.type(b"\x03\x03")
        box.leave()
    finally:
        box.close()
    return cold, int(keys) if keys else None, resident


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
                    if not os.read(self.fd, 65536):
                        return
            except OSError:
                return

    def type(self, keys):
        """Write `keys` once the child is willing to take them."""
        deadline = time.monotonic() + 5
        while keys and time.monotonic() < deadline:
            try:
                _, ready, _ = select.select([], [self.fd], [], 0.01)
                if ready:
                    keys = keys[os.write(self.fd, keys):]
            except OSError:
                return
            self.pump(0.01)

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
            out = subprocess.run(["ps", "-o", "rss=", "-p", str(self.pid)],
                                 capture_output=True, text=True).stdout.strip()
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--binary", default="target/release/servo")
    args = parser.parse_args()
    if not os.path.exists(args.binary):
        raise SystemExit(f"{args.binary} is not built: task build:release")

    cold, keys, rss = [], [], []
    for _ in range(args.runs):
        handle, path = tempfile.mkstemp(prefix="servo-tui-", suffix=".trace")
        os.close(handle)
        try:
            first, pressed, resident = run(args.binary, path)
        finally:
            os.unlink(path)
        cold.append(first * 1000)
        if pressed is not None:
            keys.append(pressed / 1000)
        if resident is not None:
            rss.append(resident / 1024)

    print(f"cold start to first frame: {statistics.median(cold):.0f}ms median, "
          f"{max(cold):.0f}ms worst, {args.runs} runs (target 150ms p95)")
    if keys:
        print(f"keypress to render:        {statistics.median(keys):.1f}ms median, "
              f"{max(keys):.1f}ms worst (target 16ms)")
    if rss:
        print(f"idle resident set:         {statistics.median(rss):.0f}MB median, "
              f"{max(rss):.0f}MB worst (target 50MB)")


if __name__ == "__main__":
    main()
