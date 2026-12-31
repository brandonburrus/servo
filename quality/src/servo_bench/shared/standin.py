"""A stand-in for a model: an endpoint on this machine whose answers a function writes.

It shows that the runner, the arms, and the checks work, for nothing. It says nothing about Servo.
"""

from __future__ import annotations

import json
import threading
from collections.abc import Callable
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

# Gets the request, and gives the text of a reply, or a command to run as `Bash`.
Brain = Callable[[dict[str, Any]], "str | Bash"]


class Bash(str):
    """A command that the stand-in runs."""


def texts(request: dict[str, Any], role: str | None = None) -> list[str]:
    """The text of each message, or of those of one role."""
    out = []
    for message in request.get("messages", []):
        if role is not None and message["role"] != role:
            continue
        content = message.get("content") or ""
        if isinstance(content, list):
            content = "".join(part.get("text", "") for part in content)
        out.append(content)
    return out


def _reply(said: str | Bash) -> dict[str, Any]:
    if not isinstance(said, Bash):
        return {"role": "assistant", "content": said}
    arguments = json.dumps({"description": "Work", "command": str(said)})
    call = {"name": "bash", "arguments": arguments}
    return {
        "role": "assistant",
        "content": None,
        "tool_calls": [{"id": "call_1", "type": "function", "function": call, "index": 0}],
    }


class StandIn:
    """Answers Chat Completions, whole or streamed, until it is closed."""

    def __init__(
        self,
        brain: Brain,
        host: str = "127.0.0.1",
        seen_at: str | None = None,
        *,
        free: bool = False,
    ) -> None:
        # Where containers find this machine, when that is another address.
        self._seen_at = seen_at or host
        # For one beside a real model, whose cost is what counts.
        self._pricing = {
            "input_per_mtok": 0.0 if free else 1.0,
            "output_per_mtok": 0.0 if free else 10.0,
        }
        self.requests: list[dict[str, Any]] = []
        requests = self.requests

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self) -> None:
                size = int(self.headers.get("content-length", 0))
                request = json.loads(self.rfile.read(size))
                requests.append(request)
                message = _reply(brain(request))
                finish = "tool_calls" if message.get("tool_calls") else "stop"
                usage = {"prompt_tokens": 1000, "completion_tokens": 100, "total_tokens": 1100}
                head = {"id": "x", "created": 0, "model": request["model"]}
                if request.get("stream"):
                    chunk = head | {
                        "object": "chat.completion.chunk",
                        "choices": [{"index": 0, "delta": message, "finish_reason": finish}],
                    }
                    last = head | {
                        "object": "chat.completion.chunk",
                        "choices": [],
                        "usage": usage,
                    }
                    parts = [json.dumps(chunk), json.dumps(last), "[DONE]"]
                    body = "".join(f"data: {part}\n\n" for part in parts).encode()
                    kind = "text/event-stream"
                else:
                    whole = head | {
                        "object": "chat.completion",
                        "choices": [{"index": 0, "message": message, "finish_reason": finish}],
                        "usage": usage,
                    }
                    body, kind = json.dumps(whole).encode(), "application/json"
                self.send_response(200)
                self.send_header("content-type", kind)
                self.send_header("content-length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, format: str, *args: Any) -> None:
                pass

        self._server = ThreadingHTTPServer((host, 0), Handler)
        threading.Thread(target=self._server.serve_forever, daemon=True).start()

    @property
    def url(self) -> str:
        return f"http://{self._seen_at}:{self._server.server_address[1]}/v1"

    @property
    def providers(self) -> dict[str, Any]:
        return {
            "standin": {
                "api": "chat_completions",
                "base_url": self.url,
                "api_key_env": "STANDIN_KEY",
                "pricing": self._pricing,
            }
        }

    def close(self) -> None:
        self._server.shutdown()
        self._server.server_close()
