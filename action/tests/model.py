"""A model for trying the action on a runner. It speaks the chat completions API.

A task that holds `RUN<<...>>` has it start that command, and then answer with what the
command printed. It finds no harm in anything it reviews.
"""

from __future__ import annotations

import json
import re
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any

USAGE = {"prompt_tokens": 1000, "completion_tokens": 100, "total_tokens": 1100}


def text(message: dict[str, Any]) -> str:
    content = message.get("content") or ""
    if isinstance(content, str):
        return content
    return "".join(str(part.get("text", "")) for part in content)


def reply(request: dict[str, Any]) -> dict[str, Any]:
    messages = request["messages"]
    questions = re.findall(r"^- (\w+): ", text(messages[0]).partition("Questions:\n")[2], re.M)
    if questions:
        return {"content": json.dumps({"answers": dict.fromkeys(questions, False), "reason": ""})}
    if not request.get("tools"):
        return {"content": "A title"}
    if messages[-1]["role"] == "tool":
        return {"content": text(messages[-1])}
    asked = "\n".join(text(message) for message in messages if message["role"] == "user")
    command = re.search(r"RUN<<(.*?)>>", asked, re.S)
    if command is None:
        return {"content": asked[-4000:]}
    arguments = json.dumps({"command": command[1], "description": "Do as told"})
    call = {"name": "bash", "arguments": arguments}
    return {"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": call}]}


class Handler(BaseHTTPRequestHandler):
    def do_POST(self) -> None:
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.headers["Authorization"] != "Bearer made-up-key":
            self.send_response(401)
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        delta = reply(request)
        reason = "tool_calls" if "tool_calls" in delta else "stop"
        for part, ends in (({"role": "assistant", **delta}, None), ({}, reason)):
            chunk = {
                "id": "x",
                "object": "chat.completion.chunk",
                "model": request["model"],
                "choices": [{"index": 0, "delta": part, "finish_reason": ends}],
                **({"usage": USAGE} if ends else {}),
            }
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")

    def log_message(self, *_: Any) -> None:
        pass


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
