"""A small client of ``servo rpc``, for what only an app or a terminal can do, such as ``/goal``."""

from __future__ import annotations

import json
import queue
import subprocess
import threading
import time
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any


class RpcError(Exception):
    """Servo refused a call, or ended."""


class App:
    """One ``servo rpc`` process that is told what to do line by line."""

    def __init__(self, command: Sequence[str], *, env: Mapping[str, str], errors: Path) -> None:
        self._errors = errors.open("wb")
        self._process = subprocess.Popen(
            list(command),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self._errors,
            env=dict(env),
        )
        self._lines: queue.Queue[bytes | None] = queue.Queue()
        self._pieces: dict[Any, str] = {}
        # What sessions told a surface to show or do, as method and parameters.
        self.told: list[tuple[str, dict[str, Any]]] = []
        self._last = 0
        threading.Thread(target=self._read, daemon=True).start()
        self.call("hello", {"protocol": 1, "client": {"name": "servo-evals", "version": "1"}})

    def _read(self) -> None:
        assert self._process.stdout is not None
        for line in self._process.stdout:
            self._lines.put(line)
        self._lines.put(None)

    def call(self, method: str, params: Mapping[str, Any], *, timeout: float = 60) -> Any:
        """Call and wait for the answer. Of what else comes, only ``ui`` messages are kept."""
        self._last += 1
        number = self._last
        message = {"jsonrpc": "2.0", "id": number, "method": method, "params": params}
        assert self._process.stdin is not None
        try:
            self._process.stdin.write(json.dumps(message).encode() + b"\n")
            self._process.stdin.flush()
        except OSError as error:
            raise RpcError(f"{method}: servo rpc has ended") from error
        until = time.monotonic() + timeout
        while True:
            try:
                line = self._lines.get(timeout=max(0.0, until - time.monotonic()))
            except queue.Empty:
                raise RpcError(f"{method}: no answer after {timeout:.0f} seconds") from None
            if line is None:
                raise RpcError(f"{method}: servo rpc has ended")
            said = self._whole(json.loads(line))
            if said is None or "method" in said or said.get("id") != number:
                continue
            if "error" in said:
                raise RpcError(f"{method}: {said['error']}")
            return said.get("result")

    def _whole(self, said: dict[str, Any]) -> dict[str, Any] | None:
        """A long message comes in pieces, and is whole with the last of them."""
        method = said.get("method", "")
        if method != "piece":
            if method.startswith("session.ui."):
                self.told.append((method.removeprefix("session."), said["params"]["params"]))
            return said
        piece = said["params"]
        text = self._pieces.pop(piece["id"], "") + piece["data"]
        if piece.get("last"):
            return self._whole(json.loads(text))
        self._pieces[piece["id"]] = text
        return None

    def session(self, handle: str, method: str, params: Mapping[str, Any]) -> Any:
        return self.call(f"session.{method}", {"handle": handle, "params": params})

    def drain(self) -> None:
        """Forget what came, so that a long wait does not fill the memory."""
        while True:
            try:
                line = self._lines.get_nowait()
            except queue.Empty:
                return
            if line is None:
                self._lines.put(None)
                raise RpcError("servo rpc has ended")
            self._whole(json.loads(line))

    def close(self) -> None:
        if self._process.stdin is not None:
            self._process.stdin.close()
        try:
            self._process.wait(timeout=20)
        except subprocess.TimeoutExpired:
            self._process.kill()
            self._process.wait()
        self._errors.close()
