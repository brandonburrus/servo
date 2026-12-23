"""Self-tests for scripts/tui-bench.py."""

from __future__ import annotations

import http.client
import importlib.util
import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "tui-bench.py"
spec = importlib.util.spec_from_file_location("tui_bench", SCRIPT)
bench = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(bench)


class TuiBenchTest(unittest.TestCase):
    def test_summary_records_medians_and_samples(self) -> None:
        result = bench.summarize([100.0, 120.0, 110.0], [10.0], [], 3)
        self.assertEqual(result["runs"], 3)
        self.assertEqual(result["cold_start_ms"]["median"], 110.0)
        self.assertEqual(result["keypress_ms"]["worst"], 10.0)
        self.assertNotIn("idle_rss_mb", result)

    def test_regression_uses_the_20_percent_rule_on_medians(self) -> None:
        baseline = {"cold_start_ms": {"median": 100.0}, "idle_rss_mb": {"median": 40.0}}
        current = {
            "cold_start_ms": {"median": 120.0},
            "idle_rss_mb": {"median": 48.0},
        }
        self.assertEqual(bench.regressions(current, baseline, 20.0), [])
        current["idle_rss_mb"]["median"] = 48.1
        failed = bench.regressions(current, baseline, 20.0)
        self.assertEqual([name for name, *_ in failed], ["idle_rss_mb"])

    def test_missing_baseline_metric_is_not_a_regression(self) -> None:
        current = {"cold_start_ms": {"median": 100.0}}
        self.assertEqual(bench.regressions(current, {}, 20.0), [])
        self.assertEqual(bench.regressions(current, {"cold_start_ms": {"median": 0}}, 20.0), [])

    def test_a_run_with_agents_says_so_and_does_not_call_its_memory_idle(self) -> None:
        result = bench.summarize([100.0], [10.0], [50.0], 1, agents=8)
        self.assertEqual(result["agents"], 8)
        self.assertNotIn("idle_rss_mb", result)
        self.assertEqual(result["rss_mb"]["median"], 50.0)
        self.assertNotIn("agents", bench.summarize([100.0], [10.0], [50.0], 1))


def asked(content: str, *more: dict, tools: bool = True) -> dict:
    """The request a session told `content` sends, with `more` messages after it."""
    request = {
        "messages": [
            {"role": "system", "content": f"help with {bench.TASK}"},
            {"role": "user", "content": content},
            *more,
        ]
    }
    if tools:
        request["tools"] = [{"type": "function"}]
    return request


class ModelTest(unittest.TestCase):
    """The endpoint the agents of `--agents` talk to."""

    def post(self, model: object, request: dict) -> http.client.HTTPResponse:
        connection = http.client.HTTPConnection(*model.server_address, timeout=5)
        self.addCleanup(connection.close)
        connection.request("POST", "/v1/chat/completions", json.dumps(request))
        response = connection.getresponse()
        self.addCleanup(response.close)
        self.assertEqual(response.status, 200)
        return response

    def choices(self, response: http.client.HTTPResponse) -> list[dict]:
        """Every choice of a reply that ends, which has to say that it did."""
        events = response.read().decode().split("\n\n")
        self.assertEqual(events[-2:], ["data: [DONE]", ""])
        return [json.loads(event.removeprefix("data: "))["choices"][0] for event in events[:-2]]

    def test_the_session_is_told_to_start_every_agent_and_then_ends_its_turn(self) -> None:
        with bench.Model(3) as model:
            started = self.choices(self.post(model, asked(bench.PROMPT)))
            call = started[0]["delta"]["tool_calls"][0]["function"]
            self.assertEqual(call["name"], "bash")
            commands = json.loads(call["arguments"])["command"].splitlines()
            self.assertEqual(len(commands), 3)
            self.assertEqual(len(set(commands)), 3)
            for command in commands:
                self.assertTrue(command.startswith("agent start "), command)
            self.assertEqual(started[-1]["finish_reason"], "tool_calls")

            result = {"role": "tool", "content": "1\n2\n3"}
            ended = self.choices(self.post(model, asked(bench.PROMPT, result)))
            self.assertTrue(ended[0]["delta"]["content"])
            self.assertEqual(ended[-1]["finish_reason"], "stop")

    def test_a_title_request_gets_an_empty_answer_and_starts_nothing(self) -> None:
        with bench.Model(1) as model:
            answer = self.choices(self.post(model, asked(bench.PROMPT, tools=False)))
            self.assertEqual([choice["delta"] for choice in answer], [{}])
            self.assertFalse(model.answered.is_set())

    def test_agents_stream_together_until_the_run_is_over(self) -> None:
        with bench.Model(2) as model:
            self.choices(self.post(model, asked(bench.PROMPT, {"role": "tool", "content": "1"})))
            one = self.post(model, asked(f"{bench.TASK} 1"))
            for _ in range(3):
                self.assertIn(b"word ", one.readline())
                one.readline()
            self.assertFalse(model.at_work(), "one of two is not every agent")
            two = self.post(model, asked(f"{bench.TASK} 2"))
            self.assertIn(b"word ", two.readline())
            self.assertTrue(model.at_work())
        for response in (one, two):
            self.assertNotIn(b"[DONE]", response.read(), "it was cut off, not finished")


class OptionsTest(unittest.TestCase):
    def fails(self, *args: str) -> str:
        """What `main` says when it refuses `args`."""
        said = io.StringIO()
        with (
            mock.patch("sys.argv", ["tui-bench.py", *args]),
            redirect_stderr(said),
            self.assertRaises(SystemExit) as refused,
        ):
            bench.main()
        return f"{refused.exception.code}\n{said.getvalue()}"

    def test_a_negative_number_of_agents_is_refused(self) -> None:
        self.assertIn("--agents takes a number of agents", self.fails("--agents", "-1"))

    def test_a_baseline_of_another_load_is_not_compared(self) -> None:
        with (
            tempfile.NamedTemporaryFile("w", suffix=".json") as baseline,
            mock.patch.object(bench, "run_with_agents", return_value=(0.1, 400, 7000)),
            mock.patch("builtins.print"),
        ):
            json.dump(bench.summarize([100.0], [0.4], [7.0], 1), baseline)
            baseline.flush()
            said = self.fails(
                *("--binary", "python3", "--runs", "1", "--agents", "8"),
                *("--baseline", baseline.name),
            )
        self.assertIn("was measured with 0 agents, not 8", said)


if __name__ == "__main__":
    unittest.main()
