#!/usr/bin/env bash
# Install the packed SDK for Python as somebody else would, and have it start the `servo` that came
# with it.
#
# Usage: install-python-package.sh VERSION DIR

set -euo pipefail

version="$1"
packages="$(cd "$2" && pwd)"

project="$(mktemp -d)"
trap 'rm -rf "$project"' EXIT
cd "$project"

uv venv --quiet
# PyPI does not have this version yet.
uv pip install --quiet --no-index --find-links "$packages" "servo-agent-sdk==${version/-rc./rc}"

cat >agent.py <<'PY'
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

from servo_agent_sdk import Agent, RunFailedError, Shell, tool


# A provider that refuses. That the refusal comes back shows that a session ran.
class Provider(BaseHTTPRequestHandler):
    def do_POST(self) -> None:
        self.send_error(400, "not today")

    def log_message(self, *_: object) -> None:
        pass


@tool
def hours() -> str:
    """Say when it is open."""
    return "9 to 6"


provider = HTTPServer(("127.0.0.1", 0), Provider)
threading.Thread(target=provider.serve_forever, daemon=True).start()
agent = Agent(
    "support",
    model="local/none",
    api_key="none",
    settings={"providers.local.base_url": f"http://127.0.0.1:{provider.server_port}"},
    shell=Shell.scratch(unsandboxed=True),
    tools=[hours],
)
try:
    agent.run_sync("hi")
except RunFailedError as error:
    print(f"servo ran: {error}")
else:
    raise SystemExit("it did not ask the provider")
PY
PATH=/usr/bin:/bin .venv/bin/python agent.py
