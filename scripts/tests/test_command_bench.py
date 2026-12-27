"""Self-tests for scripts/command-bench.py."""

from __future__ import annotations

import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("command_bench", SCRIPTS / "command-bench.py")
bench = importlib.util.module_from_spec(spec)
assert spec.loader is not None
# It imports tui-bench.py, which a run finds beside it.
with mock.patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
    spec.loader.exec_module(bench)

# Stands in for `servo run`: it asks the model what to do, runs the commands it is given,
# and prints the events of each, every call a tenth of a second long.
SERVO = """#!{python}
import json, os, subprocess, sys, urllib.request

def say(**event):
    print(json.dumps(event))

say(type="session.created", executor=next((a for a in sys.argv if "sandbox" in a), "default"))
messages = [{{"role": "user", "content": sys.argv[-1]}}]
for number in range(100):
    request = urllib.request.Request(
        os.environ["SERVO_BASE_URL"] + "/chat/completions",
        json.dumps({{"messages": messages, "tools": [1]}}).encode(),
    )
    lines = urllib.request.urlopen(request).read().decode().splitlines()
    deltas = [json.loads(line[6:])["choices"][0]["delta"] for line in lines if "choices" in line]
    calls = [call for delta in deltas for call in delta.get("tool_calls", [])]
    if not calls:
        break
    command = json.loads(calls[0]["function"]["arguments"])["command"]
    done = subprocess.run(["sh", "-c", {prefix!r} + command], capture_output=True, text=True)
    say(type="tool.started", call_id=str(number), ts="2026-01-01T00:00:00.900Z")
    say(
        type="tool.finished",
        call_id=str(number),
        ts="2026-01-01T00:00:01.000Z",
        exit_code=done.returncode,
        output_inline=done.stdout + done.stderr,
    )
    messages.append({{"role": "tool", "content": ""}})
"""


class CommandBenchTest(unittest.TestCase):
    def main(self, *args: str, prefix: str = "job() { :; }; ") -> tuple[object, str, dict]:
        """The exit code, what was said, and the recorded result of a run with `args`."""
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        servo, result = Path(scratch.name, "servo"), Path(scratch.name, "result.json")
        servo.write_text(SERVO.format(python=sys.executable, prefix=prefix), encoding="utf-8")
        servo.chmod(0o755)
        said, code = io.StringIO(), None
        argv = ["command-bench.py", "--binary", str(servo), "--json", str(result), *args]
        with mock.patch("sys.argv", argv), redirect_stdout(said), redirect_stderr(said):
            try:
                bench.main()
            except SystemExit as ended:
                code = ended.code
        recorded = json.loads(result.read_text(encoding="utf-8")) if result.exists() else {}
        return code, said.getvalue(), recorded

    def test_every_measure_has_as_many_samples_as_calls(self) -> None:
        # The timer starts a program, which the shell function of the stand-in is not.
        with mock.patch.object(bench, "HOSTED", ["true"]):
            code, said, result = self.main("--calls", "3")
        self.assertIsNone(code, said)
        for name in ("bash_ms", "hosted_ms", "process_ms"):
            self.assertEqual(len(result[name]["samples"]), 3, name)
        self.assertAlmostEqual(result["bash_ms"]["p95"], 100, places=2)
        self.assertGreater(result["hosted_ms"]["median"], 0)
        self.assertIn("3 calls under the executor default", said)

    def test_an_executor_is_chosen_for_the_session(self) -> None:
        with mock.patch.object(bench, "HOSTED", ["true"]):
            _, said, _ = self.main("--calls", "1", "--executor", "none")
        self.assertIn("sandbox.mode=none", said)

    def test_a_command_that_fails_ends_the_benchmark(self) -> None:
        code, _, result = self.main("--calls", "1", prefix="echo broken; exit 3; ")
        self.assertIn("a command failed: broken", str(code))
        self.assertEqual(result, {})

    def test_no_calls_and_no_program_are_refused(self) -> None:
        self.assertIn("--calls takes at least one call", self.main("--calls", "0")[1])
        self.assertIn("is not a program", str(self.main("--binary", "/no/such/servo")[0]))

    def test_the_timer_leaves_out_the_first_start(self) -> None:
        command = bench.timed(4, ["true"])
        done = subprocess.run(["sh", "-c", command], capture_output=True, text=True, check=True)
        self.assertEqual(len(json.loads(done.stdout)), 4)
