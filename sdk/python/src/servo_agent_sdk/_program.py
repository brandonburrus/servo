"""The `servo rpc` that the sessions of an agent run in, and what is said to it.

Threads read and write, so one `servo` serves every event loop of a program, one after the other or
at the same time. What is shared here are single operations on a `dict` or a queue and no locks,
because the garbage collector can end a session in the middle of anything.
"""

from __future__ import annotations

import asyncio
import itertools
import json
import os
import queue
import signal
import subprocess
import threading
import weakref
from collections.abc import Mapping
from concurrent.futures import Future
from typing import Any, Protocol

from ._calling import result_of
from ._errors import (
    NoServoError,
    RefusedError,
    SessionGoneError,
    WrongServoError,
    message_of,
)
from ._servo import Home
from ._version import VERSION

# What of `servo rpc` this speaks.
_PROTOCOL = 1

# The variables that `servo` gets of this program's. The rest can hold keys, and no command of the
# model's needs them.
_PASSED = (
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "USER",
    "LOGNAME",
    "SHELL",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "SERVO_MODELS_DEV_URL",
)

# Runs `servo`, and removes its temporary home once it has ended, however this program went. A
# session that is ending can still write there, and would make the folder anew, so somebody looks
# after it for a while.
_WITH_TEMPORARY_HOME = """
"$1" rpc
code=$?
{
  tries=0
  while [ "$tries" -lt 60 ]; do
    [ ! -e "$2" ] || rm -rf -- "$2"
    sleep 0.1
    tries=$((tries + 1))
  done
} </dev/null >/dev/null 2>&1 &
exit "$code"
"""

# How many bytes of a message go on one line.
_PIECE_SIZE = 256 * 1024
# The most of a message that `servo` may still be sending.
_MESSAGE_MOST = 64 * 1024 * 1024
# How long `servo` may take to say that it is there.
_TO_START_SECONDS = 30.0
# How long `servo` may take to end its sessions once this program lets it go.
_TO_END_SECONDS = 2.0
# How much of what `servo` says went wrong is kept.
_LAST_WORDS = 4 * 1024


class Listener(Protocol):
    """Who hears what a session says, on the thread that reads."""

    def hears(self, method: str, params: Any, id: Any) -> None:
        """It asks something, with the `id` of a call, or tells it."""

    def ends(self, why: str | None) -> None:
        """Nothing more comes."""


# Those of this process.
_programs: weakref.WeakSet[Program] = weakref.WeakSet()


def _after_fork() -> None:
    """A copy of this process has none of the threads, and `servo` is not its own."""
    for program in list(_programs):
        program._is_of_another_process()


os.register_at_fork(after_in_child=_after_fork)


class Program:
    """A connection to `servo rpc`."""

    def __init__(self, servo: str, home: Home, user_home: str | None) -> None:
        """Start `servo rpc` from `servo`, with its files in `home`."""
        self.home = home
        self._waiting: dict[int, Future[Any]] = {}
        self._sessions: dict[str, Listener] = {}
        self._ids = itertools.count(1)
        self._piece_ids = itertools.count(1)
        self._pieces: dict[int, list[str]] = {}
        self._held = 0
        self._last_words = b""
        self._over: str | None = None
        # What goes to `servo`. `None` ends it.
        self._to_say: queue.SimpleQueue[bytes | None] = queue.SimpleQueue()

        env = {name: os.environ[name] for name in _PASSED if name in os.environ}
        env["HOME"] = user_home or home.path
        env["SERVO_HOME"] = home.path
        command = [servo, "rpc"]
        if home.is_temporary:
            command = ["/bin/sh", "-c", _WITH_TEMPORARY_HOME, "servo", servo, home.path]
        try:
            if not (os.path.isfile(servo) and os.access(servo, os.X_OK)):
                raise NoServoError(f"{servo} is no program")
            self._process = subprocess.Popen(
                command,
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                bufsize=0,
                # What a terminal tells a whole group, such as with Ctrl-C, is for this program to
                # act on.
                start_new_session=True,
            )
        except OSError as error:
            home.remove()
            raise NoServoError(message_of(error)) from None
        except NoServoError:
            home.remove()
            raise
        self._hears_words = threading.Thread(target=self._listen_to_words, daemon=True)
        self._reads = threading.Thread(target=self._read, daemon=True)
        for thread in (
            threading.Thread(target=self._write, daemon=True),
            self._hears_words,
            self._reads,
        ):
            thread.name = "servo-agent-rpc"
            thread.start()
        _programs.add(self)
        client = {"name": "servo-agent-sdk", "version": VERSION}
        self._greeting = self._ask("hello", {"protocol": _PROTOCOL, "client": client})

    def _is_of_another_process(self) -> None:
        self._over = "it runs in the process that this one was forked from"
        self.home = Home(self.home.path, False)
        # Nobody reads the old one, and somebody could have been at it.
        self._to_say = queue.SimpleQueue()
        self._waiting.clear()
        self._sessions.clear()
        # While these are open here, `servo` would not see that the other process ended.
        for pipe in (self._process.stdin, self._process.stdout, self._process.stderr):
            if pipe is not None:
                try:
                    os.close(pipe.fileno())
                except (OSError, ValueError):
                    pass  # It is closed.

    async def greeted(self) -> None:
        """Wait until it has said hello, and hold it to this package's version."""
        answer = result_of(asyncio.wrap_future(self._greeting))
        try:
            hello = await asyncio.wait_for(answer, _TO_START_SECONDS)
        except asyncio.TimeoutError:
            raise NoServoError("it does not answer") from None
        except SessionGoneError as error:
            raise NoServoError(error._why) from None
        found, wanted = str(hello["version"]), _minor_of(VERSION)
        if _minor_of(found) != wanted:
            raise WrongServoError(found, wanted)

    @property
    def is_over(self) -> bool:
        return self._over is not None

    @property
    def why_over(self) -> str:
        words = self._last_words.decode("utf-8", "replace").strip()
        why = self._over or "servo has ended"
        return f"{why}: {words}" if words else why

    async def call(self, method: str, params: Mapping[str, Any]) -> Any:
        return await asyncio.wrap_future(self._ask(method, params))

    async def open_session(self, params: Mapping[str, Any]) -> Any:
        """Call `sessions.open`. A session that is open once nobody waits for it is closed again."""
        answer = self._ask("sessions.open", params)

        def closes(answer: Future[Any]) -> None:
            if answer.exception() is None and (opened := answer.result().get("opened")):
                closing = {
                    "handle": opened["handle"],
                    "end": True,
                    "delete": self.home.is_temporary,
                }
                self.tell("sessions.close", closing)

        try:
            return await result_of(asyncio.wrap_future(answer))
        except asyncio.CancelledError:
            answer.add_done_callback(closes)
            raise

    def closing(self, handle: str) -> dict[str, Any]:
        """How a session is closed. One that nobody could go on with is deleted."""
        return {"handle": handle, "end": True, "delete": self.home.is_temporary}

    async def call_in(
        self, handle: str, method: str, params: Mapping[str, Any] | None = None
    ) -> Any:
        """Call the session that is open as `handle`."""
        return await self.call(f"session.{method}", {"handle": handle, "params": params or {}})

    def _ask(self, method: str, params: Mapping[str, Any]) -> Future[Any]:
        number = next(self._ids)
        answer: Future[Any] = Future()
        line = self._written({"id": number, "method": method, "params": params})
        self._waiting[number] = answer
        self._put(line)
        # It can have ended before it was known that this waits.
        if self.is_over and self._waiting.pop(number, None) is not None:
            _settle(answer, error=SessionGoneError(self.why_over))
        return answer

    def tell(self, method: str, params: Mapping[str, Any]) -> None:
        """Call `method`, whatever comes of it."""
        self._put(self._written({"id": next(self._ids), "method": method, "params": params}))

    def answer(self, id: Any, result: Any) -> None:
        """Answer the call `id` of the other side."""
        self._put(self._written({"id": id, "result": result}))

    def refuse(self, id: Any, message: str, code: int = -32000) -> None:
        """Say that the call `id` of the other side has no answer."""
        self._put(self._written({"id": id, "error": {"code": code, "message": message}}))

    def listen(self, handle: str, listener: Listener) -> None:
        """Hear what the session that is open as `handle` says, from here on."""
        self._sessions[handle] = listener
        if self.is_over and self._sessions.pop(handle, None) is not None:
            listener.ends(self.why_over)

    def forget(self, handle: str) -> None:
        self._sessions.pop(handle, None)

    def let_go(self) -> None:
        """Have `servo` end its sessions and then itself, without waiting for that."""
        self._to_say.put(None)

    def end(self) -> None:
        """Let go of `servo`, and wait until it is gone."""
        self.let_go()
        try:
            self._process.wait(_TO_END_SECONDS)
        except subprocess.TimeoutExpired:
            try:
                # All that it started together, with the shell around it.
                os.killpg(self._process.pid, signal.SIGKILL)
            except OSError:
                pass  # It went just now.
            self._process.wait()
        self._ends("servo has ended")
        self.home.remove()

    @staticmethod
    def _written(message: Mapping[str, Any]) -> str:
        return json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False, allow_nan=False)

    def _put(self, message: str) -> None:
        """Send `message`, in pieces when it is too long for a line."""
        # Half a character, which Python can have in a text, would end the connection.
        line = message.encode("utf-8", "replace")
        if len(line) <= _PIECE_SIZE:
            self._to_say.put(line + b"\n")
            return
        number, sent = next(self._piece_ids), 0
        lines = []
        while sent < len(line):
            end = min(sent + _PIECE_SIZE, len(line))
            # Not within a character.
            while end < len(line) and line[end] & 0xC0 == 0x80:
                end -= 1
            data = line[sent:end].decode("utf-8")
            piece = {"id": number, "data": data, "last": end == len(line)}
            lines.append(self._written({"method": "piece", "params": piece}).encode("utf-8"))
            sent = end
        self._to_say.put(b"\n".join(lines) + b"\n")

    # Each of these three is a thread.

    def _write(self) -> None:
        pipe = self._process.stdin
        assert pipe is not None
        try:
            while (line := self._to_say.get()) is not None:
                left = memoryview(line)
                while left:
                    left = left[pipe.write(left) :]
        except OSError:
            pass  # One that reads no more is over, which its output says.
        try:
            pipe.close()
        except OSError:
            pass

    def _listen_to_words(self) -> None:
        pipe = self._process.stderr
        assert pipe is not None
        with pipe:
            while words := pipe.read(4096):
                self._last_words = (self._last_words + words)[-_LAST_WORDS:]

    def _read(self) -> None:
        pipe = self._process.stdout
        assert pipe is not None
        line: list[bytes] = []
        with pipe:
            while data := pipe.read(65536):
                *ended, rest = data.split(b"\n")
                for one in ended:
                    line.append(one)
                    whole, line = b"".join(line), []
                    try:
                        if whole.strip() and not self.is_over:
                            self._take(json.loads(whole))
                    except Exception as error:
                        self._ends(f"servo said what cannot be read: {message_of(error)}")
                        self.let_go()
                if rest:
                    line.append(rest)
        # What it said last can come a moment later.
        self._hears_words.join(0.2)
        self._ends("servo has ended")
        self.let_go()
        self._process.wait()

    def _take(self, said: Mapping[str, Any]) -> None:
        method, number = said.get("method"), said.get("id")
        params = said.get("params") or {}
        if method == "piece":
            self._join(params)
        elif method is None:
            waits = self._waiting.pop(number, None)  # type: ignore[arg-type]
            if waits is None:
                return
            if error := said.get("error"):
                data = error.get("data") or {}
                code, hint = data.get("code") or "other", data.get("hint") or ""
                _settle(waits, error=RefusedError(code, error["message"], hint))
            else:
                _settle(waits, said.get("result"))
        elif method == "sessions.ended":
            session = self._sessions.pop(params["handle"], None)
            if session is not None:
                session.ends((params.get("problem") or {}).get("message"))
        else:
            _, is_session, own = method.partition("session.")
            session = self._sessions.get(params.get("handle") or "") if is_session else None
            if session is not None:
                session.hears(own, params.get("params") or {}, number)
            elif number is not None:
                # A question that this side has no answer to must not be waited for.
                self.refuse(number, f"no {method} here", -32601)

    def _join(self, piece: Mapping[str, Any]) -> None:
        number, data = piece["id"], piece["data"]
        self._held += len(data)
        if self._held > _MESSAGE_MOST:
            raise ValueError("a message is over the limit")
        parts = self._pieces.setdefault(number, [])
        parts.append(data)
        if piece.get("last"):
            whole = "".join(self._pieces.pop(number))
            self._held -= len(whole)
            self._take(json.loads(whole))

    def _ends(self, why: str) -> None:
        if self._over is None:
            self._over = why
        for number in list(self._waiting):
            waits = self._waiting.pop(number, None)
            if waits is not None:
                _settle(waits, error=SessionGoneError(self.why_over))
        for handle in list(self._sessions):
            session = self._sessions.pop(handle, None)
            if session is not None:
                session.ends(self.why_over)


def _settle(answer: Future[Any], result: Any = None, error: Exception | None = None) -> None:
    # Nobody waits for one that was canceled.
    if not answer.set_running_or_notify_cancel():
        return
    if error is None:
        answer.set_result(result)
    else:
        answer.set_exception(error)


def _minor_of(version: str) -> str:
    """The version up to its last number, which has to be the same on both sides until 1.0."""
    return ".".join(version.split(".")[:2])
