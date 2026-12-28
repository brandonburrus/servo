"""Self-tests for scripts/record-golden-log.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

SCRIPT = Path(__file__).resolve().parents[1] / "record-golden-log.py"
spec = importlib.util.spec_from_file_location("record_golden_log", SCRIPT)
golden = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(golden)

PROMPT = '{"session_id":"01REAL","cwd":"/tmp/home","system_prompt_sha256":"f00d"}\n'
TOOLS = '{"tools_blob":"sha256:7001"}\n'
REPLIES = "".join(f'{{"reply_sha256":"{digest}"}}\n' for digest in ("0b1", "0c2", "0d3"))


class ScrubTests(unittest.TestCase):
    def test_replaces_the_session_paths_and_hashes(self) -> None:
        log = golden.scrub(PROMPT + PROMPT + REPLIES + TOOLS + TOOLS, "01REAL", "/tmp/home")
        records = [json.loads(line) for line in log.splitlines()]
        self.assertEqual(records[0]["session_id"], golden.SESSION_ID)
        self.assertEqual(records[0]["cwd"], "/work")
        self.assertEqual(records[1]["system_prompt_sha256"], "a" * 64)
        self.assertEqual(
            [record["reply_sha256"] for record in records[2:5]],
            ["b" * 64, "c" * 64, "d" * 64],
        )
        self.assertEqual(
            [record["tools_blob"] for record in records[5:]], [f"sha256:{'e' * 64}"] * 2
        )

    def test_refuses_a_log_with_a_reply_missing(self) -> None:
        short = PROMPT + REPLIES.splitlines(keepends=True)[0]
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr), self.assertRaises(SystemExit):
            golden.scrub(short, "01REAL", "/tmp/home")
        self.assertIn("found 1, 1, and 0", stderr.getvalue())


class ModelServerTests(unittest.TestCase):
    def setUp(self) -> None:
        self.server = golden.model_server()
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def ask(self, **body: Any) -> str:
        request = urllib.request.Request(
            f"http://127.0.0.1:{self.server.server_port}/v1/chat/completions",
            data=json.dumps({"model": "scenario", **body}).encode(),
        )
        with urllib.request.urlopen(request, timeout=10) as response:
            return response.read().decode()

    def test_a_title_request_takes_no_reply_from_the_script(self) -> None:
        self.assertTrue(self.ask(stream=True).endswith("data: [DONE]\n\n"))
        turns = [json.loads(self.ask(tools=[{}]))["choices"][0] for _ in golden.REPLIES]
        self.assertEqual([turn["finish_reason"] for turn in turns], ["tool_calls", "stop", "stop"])
        self.assertEqual(turns[2]["message"]["content"], "still here")

    def test_a_turn_past_the_script_fails(self) -> None:
        for _ in golden.REPLIES:
            self.ask(tools=[{}])
        with self.assertRaises(urllib.error.HTTPError) as raised:
            self.ask(tools=[{}])
        raised.exception.close()


if __name__ == "__main__":
    unittest.main()
