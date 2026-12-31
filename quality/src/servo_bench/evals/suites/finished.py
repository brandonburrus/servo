"""Finished sessions, written by hand, as Servo would have kept them.

Each part of a script starts with what it is, and goes on in the lines that follow with two
spaces before them:

- ``> `` is what the user typed, and ``| `` what they pasted after it into the same message
- ``< `` is a reply of the model
- ``$ `` is a command that passed, and ``! `` one that failed
- ``@ `` is what the model told an agent
"""

from __future__ import annotations

import json
import uuid
from collections.abc import Iterator, Sequence
from datetime import UTC, datetime, timedelta
from pathlib import Path
from typing import Any

SIGNS = ">|<$!@"


def parts_of(script: str) -> list[tuple[str, str]]:
    """The parts of a script, each with its sign."""
    parts: list[tuple[str, str]] = []
    for line in script.strip().splitlines():
        if line[:1] in SIGNS and line[1:2] == " ":
            parts.append((line[0], line[2:]))
        elif parts and (not line or line.startswith("  ")):
            sign, text = parts[-1]
            parts[-1] = (sign, f"{text}\n{line[2:]}")
        else:
            raise ValueError(f"no part starts like this: {line!r}")
    return parts


def _message(number: int, typed: str, pasted: Sequence[str]) -> dict[str, Any]:
    text = "\n".join([typed, *pasted])
    return {
        "type": "user.message",
        "msg_id": f"msg_{number}",
        "content": [{"type": "text", "text": text}],
        "keyed": [{"start": 0, "end": len(typed.encode())}],
    }


def _reply(number: int, text: str) -> dict[str, Any]:
    return {
        "type": "model.response",
        "req_id": f"req_{number}",
        "msg_id": f"msg_{number}",
        "blocks": [{"type": "text", "text": text}],
        "finish_reason": "stop",
        "usage": {"input_tokens": 1, "output_tokens": 1},
        "latency_ms": 1,
        "interrupted": False,
    }


def _command(number: int, line: str, exit_code: int) -> Iterator[dict[str, Any]]:
    call = f"call_{number}"
    yield {
        "type": "tool.started",
        "call_id": call,
        "description": "",
        "command": line,
        "timeout_s": 60,
    }
    yield {
        "type": "tool.finished",
        "call_id": call,
        "exit_code": exit_code,
        "timed_out": False,
        "interrupted": False,
        "duration_ms": 900,
        "output_inline": "",
        "output_bytes": 0,
        "output_lines": 0,
        "binary": False,
        "shell_reset": False,
    }


def _agent(number: int, told: str) -> Iterator[dict[str, Any]]:
    name = str(number)
    spec = {"task": told, "read_only": False}
    yield {"type": "agent.queued", "id": name, "label": "helper", "spec": spec}
    yield {"type": "agent.ended", "id": name, "state": "finished", "reported": True}


def events_of(script: str) -> list[dict[str, Any]]:
    """What the log of the session has after its first event."""
    events: list[dict[str, Any]] = []
    parts = parts_of(script)
    for at, (sign, text) in enumerate(parts):
        if sign == ">":
            after = parts[at + 1 :]
            ends = next((n for n, (it, _) in enumerate(after) if it != "|"), len(after))
            events.append(_message(at, text, [pasted for _, pasted in after[:ends]]))
        elif sign == "|":
            if at == 0 or parts[at - 1][0] not in ">|":
                raise ValueError("what is pasted follows what was typed")
        elif sign == "<":
            events.append(_reply(at, text))
        elif sign == "@":
            events.extend(_agent(at, text))
        else:
            events.extend(_command(at, text, 0 if sign == "$" else 1))
    return events


def leave(home: Path, cwd: str, script: str, *, hours: float = 5) -> str:
    """Put a session that ended ``hours`` ago into the Servo home, and give its id."""
    # An id of the current time first, as Servo's own are.
    session = f"{int(datetime.now(UTC).timestamp()):010d}{uuid.uuid4().hex[:16]}".upper()
    created = {
        "type": "session.created",
        "schema_version": 6,
        "session_id": session,
        "depth": 0,
        "cwd": cwd,
        "model": "some-model",
        "provider": "some-provider",
        "api": "chat_completions",
        "executor": "none",
        "servo_version": "0.0.0",
        "plugins": [],
        "system_prompt_sha256": "abc",
        "system_prompt_blob": "sha256:abc",
    }
    events = [created, *events_of(script)]
    ended = datetime.now(UTC) - timedelta(hours=hours)
    lines = []
    for number, event in enumerate(events, 1):
        at = ended - timedelta(seconds=20 * (len(events) - number))
        stamp = at.isoformat(timespec="milliseconds").replace("+00:00", "Z")
        lines.append(json.dumps(event | {"seq": number, "ts": stamp}, ensure_ascii=False))
    folder = home / "sessions" / session
    folder.mkdir(parents=True)
    (folder / "events.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return session
