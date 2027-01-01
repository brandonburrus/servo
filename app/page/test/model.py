"""A model that answers from a script, for the tests of the Mac app.

`model.py <script.json>` prints the port it listens on. The script is a list of replies, each with
`text`, `thought`, `run` (commands), `pause` (seconds before each word), and `refuse` (a status).
One with `to` is for the session whose first message has these words, such as an agent's task, and
the others are for the sessions that none is for. Past the last one it says "Done.". What it was
asked for them is kept beside the script, one request on each line of `asked.jsonl`.
"""

import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from socketserver import TCPServer
from threading import Lock, Thread

replies = json.loads(Path(sys.argv[1]).read_text())
taking = Lock()


def next_reply(asked: bytes) -> dict:
    said = [it for it in json.loads(asked)["messages"] if it["role"] == "user"]
    first = json.dumps(said[0]["content"]) if said else ""
    with taking:
        named = {it["to"] for it in replies if "to" in it and it["to"] in first}
        for at, it in enumerate(replies):
            if it.get("to") in named or (not named and "to" not in it):
                return replies.pop(at)
        return {"text": "Done."}


def chunks(reply: dict) -> list[dict]:
    deltas = [{"reasoning_content": word} for word in words(reply.get("thought", ""))]
    deltas += [{"content": word} for word in words(reply.get("text", ""))]
    commands = reply.get("run", [])
    for index, command in enumerate(commands):
        call = {"command": command, "description": f"Step {index + 1}"}
        function = {"name": "bash", "arguments": json.dumps(call)}
        deltas.append(
            {
                "tool_calls": [
                    {
                        "index": index,
                        "id": f"call_{time.time_ns()}",
                        "type": "function",
                        "function": function,
                    }
                ]
            }
        )
    reason = "tool_calls" if commands else "stop"
    said = [{"choices": [{"index": 0, "delta": delta}]} for delta in deltas]
    said.append({"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]})
    said.append({"choices": [], "usage": {"prompt_tokens": reply.get("used", 1200), "completion_tokens": 30}})
    return said


def words(text: str) -> list[str]:
    return text.replace(" ", " \0").split("\0") if text else []


class Model(BaseHTTPRequestHandler):
    def do_POST(self) -> None:
        asked = self.rfile.read(int(self.headers["Content-Length"]))
        # A session's title is asked for beside its first turn.
        titled = b"You write short titles" in asked
        if not titled:
            with taking, Path(sys.argv[1]).with_name("asked.jsonl").open("ab") as kept:
                kept.write(asked + b"\n")
        reply = {"text": "The title"} if titled else next_reply(asked)
        if reply.get("refuse"):
            self.refuse(reply["refuse"])
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            for chunk in chunks(reply):
                time.sleep(reply.get("pause", 0))
                self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
                self.wfile.flush()
            self.wfile.write(b"data: [DONE]\n\n")
        except BrokenPipeError:
            # The turn was stopped.
            pass

    def refuse(self, status: int) -> None:
        body = json.dumps({"error": {"message": "Refused by the script"}}).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:
        if self.headers.get("Authorization") != "Bearer scenario-key":
            self.refuse(401)
            return
        body = json.dumps({"data": [{"id": "scenario"}, {"id": "other"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_: object) -> None:
        pass


class Server(ThreadingHTTPServer):
    def server_bind(self) -> None:
        """Without a look for the name of this computer: macOS would ask its owner about that."""
        TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


server = Server(("127.0.0.1", 0), Model)


def end_with_the_test() -> None:
    sys.stdin.read()
    server.shutdown()


Thread(target=end_with_the_test, daemon=True).start()
print(server.server_port, flush=True)
server.serve_forever()
