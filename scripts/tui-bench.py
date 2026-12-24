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

    python3 scripts/tui-bench.py [--runs N] [--binary PATH] [--agents N]
        [--json PATH] [--baseline PATH] [--regression PCT]

`--agents` times the same key while that many agents work: a model endpoint inside
this script has the session start them and then keeps every one of them streaming
until the run is over. The run gets a home and a project of its own, so it reads no
settings and stores no session of the person who measures.

`--baseline` compares each median with a recorded JSON result and fails when it
regresses by more than `--regression` percent (20 by default), the rule in
`spec/tech/quality.md`. `--json` writes the measured result so it can be recorded
or used as a baseline later.
"""

import argparse
import fcntl
import http.server
import json
import os
import pty
import re
import select
import shutil
import signal
import statistics
import struct
import subprocess
import tempfile
import termios
import threading
import time

FIELD = re.compile(r"(\w+)=(\w*)")

# The room the surface is measured in. A pty is born 0x0 unless it is told
# otherwise, and a backend drawing into 0x0 times an empty screen.
ROWS, COLS = 40, 120

# What the person asks for and what each agent is told, which is how the endpoint
# knows whose request it has.
PROMPT = "start the agents"
TASK = "keep working on part"

# The gap between two words of an agent's answer: twenty a second, which is what a
# model that thinks before it types sends, and far more often than a frame is due.
WORD_SECONDS = 0.05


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


def reply_to(request):
    """What the scripted model does with `request`: its text, its command, and
    whether it goes on until the run is over."""
    messages = request.get("messages", [])
    told = json.dumps([m.get("content") for m in messages if m.get("role") == "user"])
    if TASK in told:
        return "word ", None, True
    if not request.get("tools"):
        # The summarizer, asking for a title. No text is no title.
        return "", None, False
    if any(message.get("role") == "tool" for message in messages):
        return "They are at work.", None, False
    return "", "start", False


class Model(http.server.ThreadingHTTPServer):
    """An OpenAI-compatible endpoint for one session that starts `agents` agents."""

    daemon_threads = True

    def __init__(self, agents):
        super().__init__(("127.0.0.1", 0), Answer)
        self.agents = agents
        self.lock = threading.Lock()
        self.streaming = 0
        self.answered = threading.Event()
        self.over = threading.Event()

    def __enter__(self):
        threading.Thread(target=self.serve_forever, args=(0.02,), daemon=True).start()
        return self

    def __exit__(self, *_):
        self.over.set()
        self.shutdown()
        self.server_close()

    def handle_error(self, request, client_address):
        """A client that hung up is a run that ended, not something to print."""

    def base_url(self):
        return f"http://127.0.0.1:{self.server_address[1]}/v1"

    def command(self):
        """The one command the session runs: a start for every agent."""
        return "\n".join(f"agent start '{TASK} {n}'" for n in range(1, self.agents + 1))

    def at_work(self):
        """Whether every agent is streaming and the session's own turn is over."""
        with self.lock:
            return self.streaming == self.agents and self.answered.is_set()


class Answer(http.server.BaseHTTPRequestHandler):
    """One request to the scripted model, answered as a stream."""

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        text, command, endless = reply_to(json.loads(self.rfile.read(length)))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if endless:
            self.stream(text)
            return
        reason = "stop"
        if text:
            self.delta({"content": text})
        if command:
            reason = "tool_calls"
            arguments = {"command": self.server.command(), "description": "Start the agents"}
            call = {"name": "bash", "arguments": json.dumps(arguments)}
            self.delta(
                {"tool_calls": [{"index": 0, "id": "call_0", "type": "function", "function": call}]}
            )
        self.delta({}, reason)
        self.wfile.write(b"data: [DONE]\n\n")
        if text:
            self.server.answered.set()

    def stream(self, word):
        """Say `word` over and over until the run is over or the agent is gone."""
        with self.server.lock:
            self.server.streaming += 1
        try:
            while not self.server.over.wait(WORD_SECONDS):
                self.delta({"content": word})
        finally:
            with self.server.lock:
                self.server.streaming -= 1

    def delta(self, delta, reason=None):
        chunk = {"choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}
        self.wfile.write(b"data: " + json.dumps(chunk).encode() + b"\n\n")
        self.wfile.flush()

    def log_message(self, *_):
        """The measurements are the output."""


def spawn(binary, trace, env, cwd=None):
    """The surface on a pty of its own, and when it was started."""
    env = dict(env)
    env["SERVO_TUI_TRACE"] = trace
    env["TERM"] = "xterm-256color"
    env["COLUMNS"] = str(COLS)
    env["LINES"] = str(ROWS)
    started = time.time()
    pid, fd = pty.fork()
    if pid == 0:
        # The geometry the backend reads, set before the surface is entered.
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        if cwd:
            os.chdir(cwd)
        os.execve(binary, [binary], env)
    return Box(pid, fd, trace), started


def cold_start(binary, box, started):
    """The seconds from the start to the first frame, and how many lines that was."""
    first = box.wait(1, time.monotonic() + 10)
    if not first:
        raise SystemExit(f"no first frame in 10s from {binary}")
    stamped = fields(first[0]).get("at_unix_us")
    if not stamped:
        raise SystemExit("the first frame carried no at_unix_us stamp")
    return int(stamped) / 1e6 - started, len(first)


def keystroke(binary, box, skip):
    """The microseconds from writing a key to the frame that drew it, which is past
    the first `skip` lines of the trace."""
    typed = box.type(b"x")
    if not typed:
        raise SystemExit(f"the key could not be written to {binary} in 5s")
    # An idle timer frame can land before the one handling the key, so this
    # waits for the frame whose `since_input_us` says it drew the key, not for
    # any new frame, and says so when none arrives instead of reporting nothing.
    after = box.wait_until(lambda line: "since_input_us=" in line, skip, time.monotonic() + 5)
    if not after:
        raise SystemExit(f"no frame followed a key in 5s from {binary}")
    landed = fields(after).get("at_unix_us")
    if not landed:
        raise SystemExit("the keypress frame carried no at_unix_us stamp")
    return round((int(landed) / 1e6 - typed) * 1e6)


def run(binary, trace):
    """One cold start and one keystroke, both measured from their trace lines."""
    box, started = spawn(binary, trace, os.environ)
    try:
        cold, seen = cold_start(binary, box, started)
        keys = keystroke(binary, box, seen)
        # The first ctrl-c clears the line and the second leaves at an idle
        # prompt; a surface that does not leave is killed, never waited on.
        resident = box.resident()
        box.type(b"\x03\x03")
        box.leave()
    finally:
        box.close()
    return cold, keys, resident


def run_with_agents(binary, trace, agents):
    """The same two while `agents` agents of the session stream their answers."""
    with tempfile.TemporaryDirectory(prefix="servo-agent-tui-") as scratch, Model(agents) as model:
        home, project = os.path.join(scratch, "home"), os.path.join(scratch, "project")
        for directory in (home, project):
            os.mkdir(directory)
        with open(os.path.join(home, "config.json"), "w", encoding="utf-8") as handle:
            json.dump({"agents": {"max_running": agents}}, handle)
        env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": home,
            "SERVO_HOME": home,
            "SERVO_MODEL": "bench/scripted",
            "SERVO_BASE_URL": model.base_url(),
            "SERVO_API_KEY_ENV": "BENCH_API_KEY",
            "BENCH_API_KEY": "bench",
            "SERVO_MODELS_DEV_URL": "",
        }
        box, started = spawn(binary, trace, env, project)
        try:
            cold, _ = cold_start(binary, box, started)
            box.type(PROMPT.encode() + b"\r")
            deadline = time.monotonic() + 20
            while not model.at_work():
                if time.monotonic() > deadline:
                    raise SystemExit(f"only {model.streaming} of {agents} agents started in 20s")
                box.pump(0.02)
            # The frames of the turn that started them are drawn, and the key lands
            # among the agents' own.
            box.pump(0.5)
            keys = keystroke(binary, box, len(lines(trace)))
            if not model.at_work():
                raise SystemExit("an agent stopped before the key was timed")
            resident = box.resident()
            # A key would ask what to do with the agents; a signal never asks.
            os.kill(box.pid, signal.SIGTERM)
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


def summarize(cold, keys, rss, runs, agents=0):
    """The recorded result for one benchmark run, with missing samples omitted."""
    result = {"runs": runs}
    if agents:
        result["agents"] = agents
    for name, values in (
        ("cold_start_ms", cold),
        ("keypress_ms", keys),
        ("rss_mb" if agents else "idle_rss_mb", rss),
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
    parser.add_argument(
        "--agents", type=int, default=0, help="time the key while this many agents work"
    )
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
    if args.agents < 0:
        parser.error(f"--agents takes a number of agents, not {args.agents}")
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
            if args.agents:
                first, pressed, resident = run_with_agents(binary, path, args.agents)
            else:
                first, pressed, resident = run(binary, path)
        finally:
            os.unlink(path)
        cold.append(first * 1000)
        if pressed is not None:
            keys.append(pressed / 1000)
        if resident is not None:
            rss.append(resident / 1024)

    result = summarize(cold, keys, rss, args.runs, args.agents)
    if args.agents:
        print(f"with {args.agents} agents at work:")
    print(
        f"cold start to first frame: {statistics.median(cold):.0f}ms median, "
        f"{max(cold):.0f}ms worst, {args.runs} runs (target 150ms p95)"
    )
    if keys:
        print(
            f"keypress to render:        {statistics.median(keys):.1f}ms median, "
            f"{max(keys):.1f}ms worst (target 16ms)"
        )
    if rss and args.agents:
        # The target is for a surface with nothing going on.
        print(
            f"resident set:              {statistics.median(rss):.0f}MB median, "
            f"{max(rss):.0f}MB worst"
        )
    elif rss:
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
        if baseline.get("agents", 0) != args.agents:
            raise SystemExit(
                f"{args.baseline} was measured with {baseline.get('agents', 0)} agents, "
                f"not {args.agents}"
            )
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
