#!/usr/bin/env python3
"""Measure the TUI's first frame, when it can take a prompt, and its keypress-to-render,
all from its own trace.

The surface writes one line per frame to the file `SERVO_TUI_TRACE` names, so the
latencies are the surface's own. Each line says when the frame landed on the wall
clock, which is the same clock this harness reads, so cold start is the gap
between spawning the binary and that stamp rather than the moment a poll noticed
the line. Loading the person's own config and the render are in it, and none of the
harness's own latency is. The first line that says `ready=true` is timed the same way:
from that frame on, a prompt can be sent, so the project's trust check, its config, the
session open, and the log replay are in that one.

A keystroke is timed from the write to that same stamp: the key waits in the
terminal's buffer until the loop reads it, and that wait is part of what pressing
a key costs, so a measurement taken from the surface's own read would leave it
out. The stamp is the frame's, not the poll's, so the harness's latency after the
frame landed is not in it.

    python3 scripts/tui-bench.py [--runs N] [--binary PATH]
        [--agents N | --stream PIECES
         | --project empty|large|worktree [--resume [--messages N]]]
        [--limit-first-frame MS] [--json PATH] [--baseline PATH] [--regression PCT]

Without `--project`, `--agents`, or `--stream` the surface starts in the current directory with the
settings of whoever measures, so the size of that project is in the numbers.

`--agents` times the same key while that many agents work: a model endpoint inside
this script has the session start them and then keeps every one of them streaming
until the run is over. The run gets a home and a project of its own, so it reads no
settings and stores no session of the person who measures.

`--stream` times a reply of that many pieces while the endpoint sends it, fifty pieces
a second. `delta` is the surface's own `since_delta_us`: how long the oldest piece a frame
draws waited since its event reached the surface's process. `piece` is measured from
outside: that same piece from the endpoint's write to the frame, so the request's
connection, the parse, the redaction, and the way from the session's process are in it
too. The key is typed in the middle of the reply. It has a home and a project of its
own, as `--agents` does.

Every run of `--stream` and `--agents` is the first start of Servo in a new home, which copies
the program there for its sessions to run from. The start is slower for it than the targets
are for, so only the other runs are held to them, whose home has the copy after the first.

`--project` measures in a project it generates, once for all the runs, with a home of
its own that trusts it. `empty` is an empty directory. `large` is a git repository with
some 5,000 directories and 70,000 files, most of them build output and packages that git
ignores, which is what the trust check walks before a session opens. `worktree` is a
linked worktree of such a repository with a tree of its own, trusted through its main
checkout. `--resume` starts every run from a session stored there, of one turn, or of as
many turns as `--messages` takes at two messages a turn. These runs also time
a key typed right after `/reload` is submitted, up to the frame that shows it. A surface
that drops the key is reported as "no frame", and the run goes on.

Every measure has a median, a p95 (nearest rank, so the worst of fewer than twenty runs)
and a worst. `--limit-first-frame` fails when the first frame's p95 is over that many
milliseconds.

`--baseline` compares each median with a recorded JSON result and fails when it
regresses by more than `--regression` percent (20 by default), the rule in
`spec/tech/quality.md`. It has to be a result of the same kind of run, and a measure it
does not have is not compared. `--json` writes the measured result so it can be recorded
or used as a baseline later.
"""

import argparse
import bisect
import contextlib
import fcntl
import http.server
import itertools
import json
import math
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
import typing

FIELD = re.compile(r"(\w+)=(\w*)")

# The kinds of project `--project` generates, and the size of the ones that are not
# empty: about what a checkout holds once it was built and its packages installed.
PROJECTS = ("empty", "large", "worktree")
DIRECTORIES, FILES = 5_000, 70_000

# How long a `--project` run waits for a frame before it goes on without it, or ends.
# A large project on a busy machine takes seconds, and that is what it is there to show.
WAIT_SECONDS = 30

# What each reply of a long session says: some 500 bytes over a few paragraphs, which is
# the size the storage benchmarks give a message.
ANSWER = "\n\n".join(["The change is in and its tests pass, so the next step can begin. " * 2] * 4)

# The skills a generated repository has, which are files the trust check reads.
SKILLS = ("review", "release", "triage", "docs")

# What git runs with: none of the person's settings, which may sign a commit.
GIT = {
    "PATH": os.environ.get("PATH", ""),
    "HOME": os.devnull,
    "GIT_CONFIG_GLOBAL": os.devnull,
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "bench",
    "GIT_AUTHOR_EMAIL": "bench@localhost",
    "GIT_COMMITTER_NAME": "bench",
    "GIT_COMMITTER_EMAIL": "bench@localhost",
}

# The room the surface is measured in. A pty is born 0x0 unless it is told
# otherwise, and a backend drawing into 0x0 times an empty screen.
ROWS, COLS = 40, 120

# What the person asks for and what each agent is told, which is how the endpoint
# knows whose request it has.
PROMPT = "start the agents"
TASK = "keep working on part"

# A key that is in nothing the surface draws by itself, so seeing it on the screen is
# seeing the key.
MARK = "¤".encode()

# The gap between two words of an agent's answer: twenty a second, which is what a
# model that thinks before it types sends, and far more often than a frame is due.
WORD_SECONDS = 0.05

# The gap between two pieces of the reply that `--stream` times: fifty a second, as a fast
# model sends them, and still longer than a frame takes, so most pieces have their own.
PIECE_SECONDS = 0.02


class Measured(typing.NamedTuple):
    """One run: seconds to the first frame and until ready, microseconds for the keys,
    and kibibytes resident. `deltas` and `pieces` are microseconds, one for each frame
    of a streamed reply. A field is None when the run could not measure it."""

    cold: float
    keys: int
    resident: int | None
    ready: float | None = None
    busy: int | None = None
    deltas: tuple = ()
    pieces: tuple = ()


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
    if PROMPT not in told or any(message.get("role") == "tool" for message in messages):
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

    def reply_to(self, request):
        """What this model does with `request`, as [`reply_to`] says it."""
        return reply_to(request)

    def say(self, answer, text):
        """Send `text` as the reply that `answer` carries."""
        answer.delta({"content": text})

    def base_url(self):
        return f"http://127.0.0.1:{self.server_address[1]}/v1"

    def command(self):
        """The one command the session runs: a start for every agent."""
        return "\n".join(f"agent start '{TASK} {n}'" for n in range(1, self.agents + 1))

    def at_work(self):
        """Whether every agent is streaming and the session's own turn is over."""
        with self.lock:
            return self.streaming == self.agents and self.answered.is_set()


class Writer(Model):
    """A model that writes one reply, a piece at a time, and keeps when it sent each."""

    def __init__(self, pieces):
        super().__init__(0)
        self.pieces = pieces
        self.sent = []

    def reply_to(self, request):
        # Without tools it is the summarizer, asking for a title. No text is no title.
        return ("the reply" if request.get("tools") else ""), None, False

    def say(self, answer, text):
        words = itertools.cycle(re.findall(r"\S+\s+", ANSWER + "\n\n"))
        for piece in itertools.islice(words, self.pieces):
            if self.over.wait(PIECE_SECONDS):
                return
            self.sent.append(time.time())
            answer.delta({"content": piece})


class Answer(http.server.BaseHTTPRequestHandler):
    """One request to the scripted model, answered as a stream."""

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        text, command, endless = self.server.reply_to(json.loads(self.rfile.read(length)))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if endless:
            self.stream(text)
            return
        reason = "stop"
        if text:
            self.server.say(self, text)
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


def isolated(home, base_url="http://127.0.0.1:1/v1"):
    """The environment of a child that knows nothing of the person who measures: a home
    of its own, and a model at `base_url`, where by default nothing answers."""
    return {
        "PATH": os.environ.get("PATH", ""),
        "HOME": home,
        "SERVO_HOME": home,
        "SERVO_MODEL": "bench/scripted",
        "SERVO_BASE_URL": base_url,
        "SERVO_API_KEY_ENV": "BENCH_API_KEY",
        "BENCH_API_KEY": "bench",
        "SERVO_MODELS_DEV_URL": "",
    }


def output(command, cwd, env):
    """What `command` printed, or the end of the benchmark with what it said."""
    done = subprocess.run(
        command, cwd=cwd, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True
    )
    if done.returncode:
        name = " ".join([os.path.basename(command[0]), *command[1:]])
        raise SystemExit(f"{name} failed in {cwd}: {done.stderr.strip()}")
    return done.stdout


def nested():
    """Directories without end, nested the way build output and installed packages
    are, and each after the one it is in."""
    yield from ("target", "target/debug", "target/debug/build", "node_modules")
    for number in itertools.count():
        for package in (f"target/debug/build/crate-{number}", f"node_modules/package-{number}"):
            for inside in ("", "/src", "/src/lib", "/src/lib/inner", "/dist"):
                yield package + inside


def tree(root, directories, files):
    """Put `files` small files in `directories` new directories below `root`."""
    made = [os.path.join(root, name) for name in itertools.islice(nested(), directories)]
    for directory in made:
        os.mkdir(directory)
    for number in range(files):
        path = os.path.join(made[number % len(made)], f"file-{number}")
        with open(path, "wb") as handle:
            handle.write(b"generated\n")


def repository(scratch, directories, files):
    """A git repository in `scratch` whose generated tree is ignored, the way build
    output is, so git has little to do and a walk of the project has much."""
    root = os.path.join(scratch, "project")
    for name in SKILLS:
        folder = os.path.join(root, ".agents", "skills", name)
        os.makedirs(folder)
        with open(os.path.join(folder, "SKILL.md"), "w", encoding="utf-8") as handle:
            handle.write(f"---\nname: {name}\ndescription: The {name} steps\n---\n\nDo it.\n")
    with open(os.path.join(root, ".gitignore"), "w", encoding="utf-8") as handle:
        handle.write("target/\nnode_modules/\n")
    output(["git", "init", "--quiet"], root, GIT)
    output(["git", "add", "--all"], root, GIT)
    output(["git", "commit", "--quiet", "--message", "start"], root, GIT)
    tree(root, directories, files)
    return root


def linked(root, directories, files):
    """A linked worktree beside the repository at `root`, built in as well, so what
    walks a worktree and its main checkout has two trees to walk."""
    path = os.path.join(os.path.dirname(root), "worktree")
    output(["git", "worktree", "add", "--quiet", "-b", "bench", path], root, GIT)
    tree(path, directories, files)
    return path


class Place(typing.NamedTuple):
    """Where a `--project` run starts, and what it is started with."""

    env: dict
    cwd: str
    arguments: list


@contextlib.contextmanager
def project(binary, kind, resume, messages=None):
    """A trusted project of `kind` with a home of its own, for as long as it is used."""
    with tempfile.TemporaryDirectory(prefix="servo-agent-tui-") as scratch:
        env = isolated(os.path.join(scratch, "home"))
        os.mkdir(env["HOME"])
        if kind == "empty":
            root = os.path.join(scratch, "project")
            os.mkdir(root)
        else:
            root = repository(scratch, DIRECTORIES, FILES)
        # Only the main checkout is trusted: a worktree of it takes that trust over,
        # which is how a person's worktrees start.
        output([binary, "trust", "grant"], root, env)
        cwd = linked(root, DIRECTORIES, FILES) if kind == "worktree" else root
        arguments = []
        if resume:
            session = stored_session(binary, cwd, env)
            if messages:
                stored = os.path.join(env["SERVO_HOME"], "sessions", session)
                lengthen(os.path.join(stored, "events.jsonl"), messages)
            arguments = ["session", "resume", session]
        yield Place(env, cwd, arguments)


def end_sessions(binary, env):
    """End what goes on in the home of `env` without a terminal. A binary from before
    sessions did has no such command, and nothing to end."""
    command = [binary, "session", "stop", "--all"]
    subprocess.run(command, cwd=env["HOME"], env=env, stdin=subprocess.DEVNULL, capture_output=True)


def stored_session(binary, cwd, env):
    """The id of a new session in `cwd` that has run one turn."""
    with Model(0) as model:
        env = env | {"SERVO_BASE_URL": model.base_url()}
        events = output([binary, "run", "--json", "say hello"], cwd, env)
    return json.loads(events.splitlines()[0])["session_id"]


def lengthen(log, messages):
    """Repeat the one turn in the event log at `log` until it has `messages` messages."""
    with open(log, encoding="utf-8") as handle:
        events = [json.loads(line) for line in handle]
    kinds = [event["type"] for event in events]
    begins, ends = kinds.index("user.message"), kinds.index("turn.finished") + 1
    long = events[:begins]
    for number in range((messages + 1) // 2):
        for event in events[begins:ends]:
            event = dict(event)
            for name in ("msg_id", "turn_id", "req_id"):
                if name in event:
                    event[name] = f"{event[name]}_{number}"
            if event["type"] == "model.response":
                event["blocks"] = [{"type": "text", "text": f"Answer {number}. {ANSWER}"}]
            long.append(event)
    with open(log, "w", encoding="utf-8") as handle:
        for seq, event in enumerate(long, 1):
            handle.write(json.dumps(event | {"seq": seq}) + "\n")


def spawn(binary, trace, env, cwd=None, arguments=()):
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
        os.execve(binary, [binary, *arguments], env)
    return Box(pid, fd, trace), started


def cold_start(binary, box, started, seconds=10):
    """The seconds from the start to the first frame, and how many lines that was."""
    first = box.wait(1, time.monotonic() + seconds)
    if not first:
        raise SystemExit(f"no first frame in {seconds}s from {binary}")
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


def ready_after(box, started, seconds=10):
    """The seconds from the start to the first frame that can send a prompt, or None
    when no frame says it can: the binary is older than the field, or the surface is
    still asking whether to trust the project."""
    if "ready" not in fields(lines(box.trace)[0]):
        return None
    able = box.wait_until(
        lambda line: fields(line).get("ready") == "true", 0, time.monotonic() + seconds
    )
    return int(fields(able)["at_unix_us"]) / 1e6 - started if able else None


def key_during(box, command):
    """The microseconds from writing a key, right after submitting `command`, to the
    frame that drew it, or None when no frame did.

    A frame that says it follows a key may still have dropped it, so the key is one the
    surface never draws by itself, and it has to reach the screen. It is the last key of
    the run, which makes the last frame to follow a key the one that drew it.
    """
    box.type(command.encode())
    # What was typed is drawn, so the frames past `skip` follow Enter and the key.
    box.pump(0.5)
    skip = len(lines(box.trace))
    box.drawn.clear()
    box.type(b"\r")
    typed = box.type(MARK)
    deadline = time.monotonic() + WAIT_SECONDS
    while MARK not in box.drawn:
        if typed is None or time.monotonic() > deadline:
            return None
        box.pump(0.02)
    # A frame's line is written after the frame.
    box.pump(0.2)
    after = [line for line in lines(box.trace)[skip:] if "since_input_us=" in line]
    return round(int(fields(after[-1])["at_unix_us"]) - typed * 1e6) if after else None


def run(binary, trace):
    """One cold start and one keystroke, both measured from their trace lines."""
    box, started = spawn(binary, trace, os.environ)
    try:
        cold, seen = cold_start(binary, box, started)
        keys = keystroke(binary, box, seen)
        ready = ready_after(box, started)
        # The first ctrl-c clears the line and the second leaves at an idle
        # prompt; a surface that does not leave is killed, never waited on.
        resident = box.resident()
        box.type(b"\x03\x03")
        box.leave()
    finally:
        box.close()
    return Measured(cold, keys, resident, ready)


def run_in_project(binary, trace, place):
    """The same in a generated project, and then a key typed while `/reload` runs."""
    box, started = spawn(binary, trace, place.env, place.cwd, place.arguments)
    try:
        cold, seen = cold_start(binary, box, started, WAIT_SECONDS)
        keys = keystroke(binary, box, seen)
        ready = ready_after(box, started, WAIT_SECONDS)
        if ready is None and "ready" in fields(lines(trace)[0]):
            raise SystemExit(f"{binary} was never ready for a prompt in {WAIT_SECONDS}s")
        resident = box.resident()
        # The key above is still on the line the command is typed on.
        box.type(b"\x7f")
        busy = key_during(box, "/reload")
        os.kill(box.pid, signal.SIGTERM)
        box.leave()
    finally:
        box.close()
        end_sessions(binary, place.env)
    return Measured(cold, keys, resident, ready, busy)


@contextlib.contextmanager
def bare_project():
    """A new home and an empty project beside it, for as long as they are used."""
    with tempfile.TemporaryDirectory(prefix="servo-agent-tui-") as scratch:
        home, project = os.path.join(scratch, "home"), os.path.join(scratch, "project")
        for directory in (home, project):
            os.mkdir(directory)
        yield home, project


def waits(written, sent):
    """What each frame in the trace lines `written` says of a reply whose pieces were
    `sent` then: the microseconds its oldest piece waited in the surface, and the
    microseconds since that piece was sent.

    The oldest piece of a frame is the last one sent before the surface had it, as long as
    a piece reaches the surface before the next is sent. Only frames from the first piece
    to the last count, since what follows a reply is drawn too.
    """
    sent = [round(at * 1e6) for at in sent]
    waited, taken = [], []
    for line in written:
        frame = fields(line)
        if "since_delta_us" not in frame:
            continue
        landed, wait = int(frame["at_unix_us"]), int(frame["since_delta_us"])
        piece = bisect.bisect_right(sent, landed - wait) - 1
        if piece >= 0 and landed <= sent[-1]:
            waited.append(wait)
            taken.append(landed - sent[piece])
    return tuple(waited), tuple(taken)


def run_streaming(binary, trace, length):
    """One cold start, and a reply of `length` pieces with a key typed in its middle."""
    with bare_project() as (home, project), Writer(length) as model:
        env = isolated(home, model.base_url())
        box, started = spawn(binary, trace, env, project)
        try:
            cold, _ = cold_start(binary, box, started)
            ready = ready_after(box, started)
            box.type(b"write\r")
            deadline = time.monotonic() + 20 + 2 * length * PIECE_SECONDS

            def until(done):
                while not done():
                    if time.monotonic() > deadline:
                        raise SystemExit(f"only {len(model.sent)} of {length} pieces were sent")
                    box.pump(0.02)

            until(lambda: len(model.sent) >= length // 2)
            keys = keystroke(binary, box, len(lines(trace)))
            until(model.answered.is_set)
            box.pump(0.5)
            deltas, pieces = waits(lines(trace), model.sent)
            if not deltas:
                raise SystemExit(f"{binary} drew no frame while the reply was sent")
            resident = box.resident()
            os.kill(box.pid, signal.SIGTERM)
            box.leave()
        finally:
            box.close()
            end_sessions(binary, env)
        return Measured(cold, keys, resident, ready, deltas=deltas, pieces=pieces)


def run_with_agents(binary, trace, agents):
    """The same two while `agents` agents of the session stream their answers."""
    with bare_project() as (home, project), Model(agents) as model:
        with open(os.path.join(home, "config.json"), "w", encoding="utf-8") as handle:
            json.dump({"agents": {"max_running": agents}}, handle)
        env = isolated(home, model.base_url())
        box, started = spawn(binary, trace, env, project)
        try:
            cold, _ = cold_start(binary, box, started)
            ready = ready_after(box, started)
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
            end_sessions(binary, env)
        return Measured(cold, keys, resident, ready)


class Box:
    """A child on a pty whose screen is drained so it never blocks on output. What it
    drew is kept in `drawn`."""

    def __init__(self, pid, fd, trace):
        self.pid = pid
        self.fd = fd
        self.trace = trace
        self.left = False
        self.drawn = bytearray()

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                ready, _, _ = select.select([self.fd], [], [], 0.01)
                if ready:
                    seen = os.read(self.fd, 65536)
                    if not seen:
                        return
                    self.drawn += seen
                    self.answer(seen)
            except OSError:
                return

    def answer(self, seen):
        """Say what terminal this is, the way a real one would.

        The surface asks the primary device attributes question once its first
        frame is up, and gives up on an answer after two seconds. A pty that never
        answers is a terminal nobody has; a VT100 with advanced video is what
        iTerm2 and Ghostty look like from here, so the box answers as one.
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
        """The resident set in kibibytes of the child and what it started, which is the
        process of its session, while it sits at an idle prompt."""
        try:
            out = subprocess.run(
                ["ps", "-axo", "pid=,ppid=,rss="], capture_output=True, text=True
            ).stdout
        except OSError:
            return None
        rows = [[int(field) for field in line.split()] for line in out.splitlines()]
        return sum(rss for pid, parent, rss in rows if self.pid in (pid, parent)) or None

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


def p95(values):
    """The 95th percentile by nearest rank, so always a value that was measured. For
    fewer than twenty it is the worst one."""
    return sorted(values)[math.ceil(95 * len(values) / 100) - 1]


def metric(values):
    """What a result records of the samples `values`."""
    return {
        "median": statistics.median(values),
        "p95": p95(values),
        "worst": max(values),
        "samples": values,
    }


def summarize(
    cold, keys, rss, runs, agents=0, ready=(), busy=(), no_frame=0, stream=0, deltas=(), pieces=()
):
    """The recorded result for one benchmark run, with missing samples omitted."""
    result = {"runs": runs}
    if agents:
        result["agents"] = agents
    if stream:
        result["stream"] = stream
    if no_frame:
        result["reload_key_no_frame"] = no_frame
    for name, values in (
        ("cold_start_ms", cold),
        ("ready_ms", ready),
        ("keypress_ms", keys),
        ("reload_key_ms", busy),
        ("delta_ms", deltas),
        ("piece_ms", pieces),
        ("rss_mb" if agents or stream else "idle_rss_mb", rss),
    ):
        if values:
            result[name] = metric(values)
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


def traced(measure, binary, *arguments):
    """One run of `measure`, with a trace file of its own."""
    handle, path = tempfile.mkstemp(prefix="servo-agent-tui-", suffix=".trace")
    os.close(handle)
    try:
        return measure(binary, path, *arguments)
    finally:
        os.unlink(path)


def spread(metric, digits):
    """How one metric of a result reads in a line of the report."""
    return ", ".join(f"{metric[name]:.{digits}f}ms {name}" for name in ("median", "p95", "worst"))


def where(result):
    """The place a result was measured in, which a comparison has to share."""
    if "project" not in result:
        return "in the current directory"
    article = "an" if result["project"] == "empty" else "a"
    stored = ", resumed" if result.get("resume") else ""
    if "messages" in result:
        stored += f" with {result['messages']} messages"
    return f"in {article} {result['project']} project{stored}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--binary", default="target/release/servo")
    parser.add_argument(
        "--agents", type=int, default=0, help="time the key while this many agents work"
    )
    parser.add_argument(
        "--stream",
        type=int,
        default=0,
        metavar="PIECES",
        help="time a reply of this many pieces while it is sent",
    )
    parser.add_argument(
        "--project", choices=PROJECTS, help="measure in a generated project and a home of its own"
    )
    parser.add_argument(
        "--resume", action="store_true", help="start from a session stored in the --project"
    )
    parser.add_argument(
        "--messages", type=int, metavar="N", help="how many messages the --resume session has"
    )
    parser.add_argument(
        "--limit-first-frame",
        type=float,
        metavar="MS",
        help="fail when the first frame's p95 is over this many milliseconds",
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
    if args.resume and not args.project:
        parser.error("--resume needs a --project to store its session in")
    if args.messages is not None and not args.resume:
        parser.error("--messages needs a --resume, whose session it is the length of")
    if args.messages is not None and args.messages < 1:
        parser.error(f"--messages takes at least one message, not {args.messages}")
    if args.agents and args.project:
        parser.error("--agents makes a project of its own, so it does not take --project")
    if args.stream and args.stream < 2:
        parser.error(f"--stream takes at least two pieces, not {args.stream}")
    if args.stream and (args.agents or args.project):
        parser.error("--stream makes a project of its own, so it takes no --agents or --project")
    # Asked this way round so that a NaN, which no frame is ever over, is refused too.
    if args.limit_first_frame is not None and not args.limit_first_frame > 0:
        parser.error(
            "--limit-first-frame takes a number of milliseconds above zero, "
            f"not {args.limit_first_frame:g}"
        )
    binary = locate(args.binary)
    if binary is None:
        raise SystemExit(
            f"{args.binary} is not a program: build it with `task build:release`, "
            "or point --binary at the one to measure"
        )

    if args.project:
        with project(binary, args.project, args.resume, args.messages) as place:
            runs = [traced(run_in_project, binary, place) for _ in range(args.runs)]
    elif args.stream:
        runs = [traced(run_streaming, binary, args.stream) for _ in range(args.runs)]
    elif args.agents:
        runs = [traced(run_with_agents, binary, args.agents) for _ in range(args.runs)]
    else:
        runs = [traced(run, binary) for _ in range(args.runs)]
    cold = [run.cold * 1000 for run in runs]
    keys = [run.keys / 1000 for run in runs]
    rss = [run.resident / 1024 for run in runs if run.resident is not None]
    ready = [run.ready * 1000 for run in runs if run.ready is not None]
    busy = [run.busy / 1000 for run in runs if run.busy is not None]
    no_frame = len(runs) - len(busy) if args.project else 0

    deltas = [wait / 1000 for run in runs for wait in run.deltas]
    pieces = [wait / 1000 for run in runs for wait in run.pieces]

    result = summarize(
        cold,
        keys,
        rss,
        args.runs,
        args.agents,
        ready,
        busy,
        no_frame,
        args.stream,
        deltas,
        pieces,
    )
    if args.project:
        result["project"] = args.project
        if args.resume:
            result["resume"] = True
        if args.messages:
            result["messages"] = args.messages
    if args.agents:
        print(f"with {args.agents} agents at work:")
    if args.stream:
        print(f"while a reply of {args.stream} pieces arrives:")
    if args.project:
        print(f"{where(result)}:")
    first_start = args.stream or args.agents
    print(
        f"cold start to first frame: {spread(result['cold_start_ms'], 0)}, {args.runs} runs "
        + ("(in a new home)" if first_start else "(target 40ms p95)")
    )
    if ready:
        print(
            f"ready for a prompt:        {spread(result['ready_ms'], 0)} "
            + ("(in a new home)" if first_start else "(target 250ms p95)")
        )
    print(f"keypress to render:        {spread(result['keypress_ms'], 1)} (target 16ms)")
    if deltas:
        print(f"delta to render:           {spread(result['delta_ms'], 1)} (target 50ms p95)")
    if pieces:
        print(f"piece sent to render:      {spread(result['piece_ms'], 1)}")
    if busy:
        print(f"key while /reload runs:    {spread(result['reload_key_ms'], 1)}")
    if no_frame:
        print(f"key while /reload runs:    no frame in {no_frame} of {args.runs} runs")
    if rss and (args.agents or args.stream):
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
    failed = False
    first = result["cold_start_ms"]["p95"]
    if args.limit_first_frame is not None and first > args.limit_first_frame:
        print(
            f"first frame p95 {first:.1f}ms is over the limit of {args.limit_first_frame:g}ms "
            "(--limit-first-frame)"
        )
        failed = True
    if args.baseline:
        with open(args.baseline, encoding="utf-8") as handle:
            baseline = json.load(handle)
        if baseline.get("stream", 0) != args.stream:
            raise SystemExit(
                f"{args.baseline} was measured with a reply of {baseline.get('stream', 0)} "
                f"pieces, not {args.stream}"
            )
        if baseline.get("agents", 0) != args.agents:
            raise SystemExit(
                f"{args.baseline} was measured with {baseline.get('agents', 0)} agents, "
                f"not {args.agents}"
            )
        if where(baseline) != where(result):
            raise SystemExit(f"{args.baseline} was measured {where(baseline)}, not {where(result)}")
        for name, old, new, change in regressions(result, baseline, args.regression):
            print(
                f"regression: {name} median {new:.1f} vs baseline {old:.1f} "
                f"(+{change:.0f}%, limit {args.regression:g}%)"
            )
            failed = True
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
