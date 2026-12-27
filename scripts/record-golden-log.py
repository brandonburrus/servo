#!/usr/bin/env python3
"""Record the session log a release writes, as a fixture later builds must read.

Usage: record-golden-log.py [--binary target/debug/servo] [--out-dir DIR]

Runs the built binary headless against a scripted model on loopback, with its own
HOME, then resumes and renames the session. The log is written to
`core/tests/fixtures/logs/<version>.jsonl` with the session id, paths, and the
prompt, reply, and tool list hashes replaced by the placeholders the store tests
expect. The version comes from the binary and must match the workspace, so a stale
build is refused, and an existing fixture is never overwritten: it is what that
release wrote. scripts/prepare-release.py runs this for the release pull request.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import tomllib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, NoReturn

ROOT = Path(__file__).resolve().parent.parent
SESSION_ID = "01J00000000000000000000000"
TITLE = "Golden log"
REPLIES: list[dict[str, Any]] = [
    {
        "content": None,
        "tool_calls": [
            {
                "id": "call_0",
                "type": "function",
                "function": {
                    "name": "bash",
                    "arguments": json.dumps(
                        {
                            "command": "pwd && job list",
                            "description": "show the directory and the jobs",
                        }
                    ),
                },
            }
        ],
    },
    {"content": "done"},
    {"content": "still here"},
]


def fail(message: str) -> NoReturn:
    print(f"error: {message}", file=sys.stderr)
    raise SystemExit(1)


def scrub(log: str, session: str, home: str) -> str:
    """Replace what differs between two recordings of the same session."""
    log = log.replace(session, SESSION_ID).replace(home, "/work")
    prompts = dict.fromkeys(re.findall(r'"system_prompt_sha256":"(\w+)"', log))
    replies = dict.fromkeys(re.findall(r'"reply_sha256":"(\w+)"', log))
    tools = dict.fromkeys(re.findall(r'"tools_blob":"sha256:(\w+)"', log))
    if len(prompts) != 1 or len(replies) != len(REPLIES) or len(tools) != 1:
        fail(
            f"expected 1 prompt, {len(REPLIES)} replies, and 1 tool list, "
            f"found {len(prompts)}, {len(replies)}, and {len(tools)}"
        )
    for digest, letter in zip([*prompts, *replies, *tools], "abcde", strict=True):
        log = log.replace(digest, letter * 64)
    return log


def model_server() -> ThreadingHTTPServer:
    """A Chat Completions endpoint that plays `REPLIES` to the turns in order.

    A request without tools is the session title, asked beside the turns. It gets
    an empty answer, which is no title, so the recording does not depend on when
    it lands.
    """
    script = iter(REPLIES)
    lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_: object) -> None:
            pass

        def do_POST(self) -> None:
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            with lock:
                message = next(script, None) if body.get("tools") else {"content": ""}
            if message is None:
                self.send_error(500, "the script has no reply left")
                return
            finish = "tool_calls" if "tool_calls" in message else "stop"
            message = {"role": "assistant", **message}
            streamed = bool(body.get("stream"))
            reply = {
                "id": "golden",
                "model": body["model"],
                "choices": [
                    {
                        "index": 0,
                        "delta" if streamed else "message": message,
                        "finish_reason": finish,
                    }
                ],
                "usage": {"prompt_tokens": 10, "completion_tokens": 2},
            }
            text = json.dumps(reply)
            if streamed:
                text = f"data: {text}\n\ndata: [DONE]\n\n"
            data = text.encode()
            self.send_response(200)
            self.send_header(
                "Content-Type", "text/event-stream" if streamed else "application/json"
            )
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    return ThreadingHTTPServer(("127.0.0.1", 0), Handler)


def record(binary: Path, home: Path) -> str:
    """The scrubbed log of one session: a tool call, a resume, and a rename."""
    server = model_server()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = {
        "PATH": f"{binary.parent}{os.pathsep}/usr/bin{os.pathsep}/bin",
        "HOME": str(home),
        "SERVO_MODEL": "mock/scenario",
        "SERVO_BASE_URL": f"http://127.0.0.1:{server.server_port}/v1",
        "SERVO_API_KEY_ENV": "GOLDEN_LOG_KEY",
        "GOLDEN_LOG_KEY": "unused",
        "SERVO_MODELS_DEV_URL": "",
    }

    def servo(*args: str) -> None:
        # `servo run` reads a piped stdin to its end, and one inherited from an agent's
        # shell never ends.
        subprocess.run(
            [binary, *args],
            cwd=home,
            env=env,
            stdin=subprocess.DEVNULL,
            check=True,
            timeout=120,
        )

    try:
        servo("run", "--no-stream", "hello")
        logs = list(home.glob(".servo/sessions/*/events.jsonl"))
        if len(logs) != 1:
            fail(f"expected one session, found {len(logs)}")
        session = logs[0].parent.name
        servo("run", "--no-stream", f"--resume={session}", "again")
        servo("session", "rename", session, TITLE)
    finally:
        server.shutdown()
        server.server_close()
    return scrub(logs[0].read_text(), session, str(home))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/servo")
    parser.add_argument("--out-dir", type=Path, default=ROOT / "core/tests/fixtures/logs")
    args = parser.parse_args()

    binary = args.binary.resolve()
    if not binary.is_file():
        fail(f"{binary} does not exist; run `cargo build -p servo-agent --locked` first")
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
    version = manifest["workspace"]["package"]["version"]
    built = subprocess.run(
        [binary, "--version"], capture_output=True, text=True, check=True
    ).stdout.split()[0]
    if built != version:
        fail(f"{binary} is {built} but the workspace is {version}; rebuild it")
    out = args.out_dir / f"{version}.jsonl"
    if out.exists():
        fail(f"{out} exists; a release's log is never rewritten")

    with tempfile.TemporaryDirectory(prefix="servo-golden-") as directory:
        log = record(binary, Path(directory).resolve())
    out.write_text(log)
    print(f"wrote {out}")


if __name__ == "__main__":
    main()
