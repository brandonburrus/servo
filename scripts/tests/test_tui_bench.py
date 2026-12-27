"""Self-tests for scripts/tui-bench.py."""

from __future__ import annotations

import http.client
import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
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

    def test_the_p95_is_the_nearest_rank_of_what_was_measured(self) -> None:
        hundred = [float(n) for n in range(100, 0, -1)]
        self.assertEqual(bench.summarize(hundred, [], [], 100)["cold_start_ms"]["p95"], 95.0)
        twenty = hundred[80:]
        self.assertEqual(bench.summarize(twenty, [], [], 20)["cold_start_ms"]["p95"], 19.0)

    def test_the_p95_of_fewer_than_twenty_runs_is_the_worst_one(self) -> None:
        for samples in ([7.0], [3.0, 9.0, 1.0], [float(n) for n in range(19)]):
            cold = bench.summarize(samples, [], [], len(samples))["cold_start_ms"]
            self.assertEqual(cold["p95"], cold["worst"])

    def test_a_project_run_records_ready_and_the_key_typed_while_a_command_ran(self) -> None:
        result = bench.summarize(
            [100.0, 120.0], [1.0], [7.0], 2, ready=[210.0, 230.0], busy=[900.0, 700.0]
        )
        self.assertEqual(result["ready_ms"]["median"], 220.0)
        self.assertEqual(result["ready_ms"]["p95"], 230.0)
        self.assertEqual(result["plugin_key_ms"]["worst"], 900.0)
        self.assertNotIn("plugin_key_no_frame", result)

    def test_a_key_that_no_frame_drew_is_counted_and_not_timed(self) -> None:
        some = bench.summarize([100.0] * 3, [], [], 3, busy=[900.0], no_frame=2)
        self.assertEqual(some["plugin_key_no_frame"], 2)
        self.assertEqual(some["plugin_key_ms"]["samples"], [900.0])
        none = bench.summarize([100.0], [], [], 1, no_frame=1)
        self.assertEqual(none["plugin_key_no_frame"], 1)
        self.assertNotIn("plugin_key_ms", none)

    def test_a_trace_that_says_nothing_about_ready_records_nothing_about_it(self) -> None:
        self.assertNotIn("ready_ms", bench.summarize([100.0], [10.0], [], 1))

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

    def test_a_prompt_that_wants_no_agents_is_only_answered(self) -> None:
        with bench.Model(0) as model:
            answer = self.choices(self.post(model, asked("say hello")))
            self.assertTrue(answer[0]["delta"]["content"])
            self.assertEqual(answer[-1]["finish_reason"], "stop")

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


class StreamTest(unittest.TestCase):
    """The reply of `--stream`, and what the frames that drew it say."""

    def frame(self, at: float, waited: float) -> str:
        """The line of a frame that landed at `at` seconds, after a wait in seconds."""
        return f"DEBUG at_unix_us={round(at * 1e6)} since_delta_us={round(waited * 1e6)}"

    def test_a_frame_is_timed_from_its_oldest_piece(self) -> None:
        # The second frame drew two pieces, and the older of them waited longer.
        lines = [self.frame(10.005, 0.004), self.frame(10.050, 0.029)]
        waited, taken = bench.waits(lines, [10.0, 10.020, 10.040, 10.060])
        self.assertEqual(waited, (4_000, 29_000))
        self.assertEqual(taken, (5_000, 30_000))

    def test_frames_that_draw_no_piece_are_not_counted(self) -> None:
        lines = [
            self.frame(9.9, 0.001),
            "DEBUG at_unix_us=10010000 since_input_us=5",
            self.frame(10.5, 0.001),
        ]
        self.assertEqual(bench.waits(lines, [10.0, 10.020]), ((), ()))

    def test_a_reply_has_as_many_pieces_as_asked_for(self) -> None:
        with bench.Writer(3) as model:
            connection = http.client.HTTPConnection(*model.server_address, timeout=5)
            self.addCleanup(connection.close)
            connection.request("POST", "/v1/chat/completions", json.dumps(asked("write")))
            said = connection.getresponse().read().decode()
            self.assertEqual(said.count('"content"'), 3)
            self.assertIn("[DONE]", said)
            self.assertEqual(len(model.sent), 3)
            self.assertTrue(model.answered.is_set())

    def test_what_a_reply_took_is_in_the_result(self) -> None:
        result = bench.summarize([1.0], [], [70.0], 1, stream=9, deltas=[2.0], pieces=[3.0])
        self.assertEqual(result["stream"], 9)
        self.assertEqual(result["delta_ms"]["p95"], 2.0)
        self.assertEqual(result["piece_ms"]["p95"], 3.0)
        self.assertNotIn("idle_rss_mb", result)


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
            mock.patch.object(
                bench, "run_with_agents", return_value=bench.Measured(0.1, 400, 7000)
            ),
            mock.patch("builtins.print"),
        ):
            json.dump(bench.summarize([100.0], [0.4], [7.0], 1), baseline)
            baseline.flush()
            said = self.fails(
                *("--binary", "python3", "--runs", "1", "--agents", "8"),
                *("--baseline", baseline.name),
            )
        self.assertIn("was measured with 0 agents, not 8", said)

    def test_a_resume_and_agents_are_refused_where_they_mean_nothing(self) -> None:
        self.assertIn("--resume needs a --project", self.fails("--resume"))
        self.assertIn(
            "--agents makes a project of its own",
            self.fails("--agents", "2", "--project", "large"),
        )
        self.assertIn("invalid choice: 'huge'", self.fails("--project", "huge"))
        self.assertIn(
            "--messages needs a --resume", self.fails("--project", "empty", "--messages", "10")
        )

    def test_a_reply_that_cannot_be_timed_is_refused(self) -> None:
        for number in ("1", "-4"):
            self.assertIn("--stream takes at least two pieces", self.fails("--stream", number))
        self.assertIn(
            "--stream makes a project of its own", self.fails("--stream", "9", "--agents", "2")
        )

    def test_a_session_without_a_message_is_refused(self) -> None:
        for number in ("0", "-1"):
            self.assertIn(
                "--messages takes at least one message",
                self.fails("--project", "empty", "--resume", "--messages", number),
            )

    def test_a_limit_that_no_frame_could_meet_is_refused(self) -> None:
        for limit in ("0", "-5", "nan"):
            self.assertIn(
                "--limit-first-frame takes a number of milliseconds above zero",
                self.fails("--limit-first-frame", limit),
            )


def entries(root: Path) -> tuple[int, int]:
    """How many directories and files are below `root`, git's own left out."""
    found = [path for path in root.rglob("*") if ".git" not in path.relative_to(root).parts]
    return sum(path.is_dir() for path in found), sum(path.is_file() for path in found)


class TreeTest(unittest.TestCase):
    """The project that `--project` generates."""

    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name).resolve()

    def test_a_tree_has_the_size_asked_for_and_is_nested(self) -> None:
        bench.tree(self.scratch, 40, 123)
        self.assertEqual(entries(self.scratch), (40, 123))
        depths = {len(path.relative_to(self.scratch).parts) for path in self.scratch.rglob("*")}
        self.assertGreaterEqual(max(depths), 6)
        for name in ("target", "node_modules"):
            self.assertTrue((self.scratch / name).is_dir(), name)

    def test_the_smallest_tree_is_one_directory_with_every_file(self) -> None:
        bench.tree(self.scratch, 1, 3)
        self.assertEqual(entries(self.scratch), (1, 3))

    def test_a_tree_is_not_made_over_another_one(self) -> None:
        bench.tree(self.scratch, 2, 1)
        with self.assertRaises(FileExistsError):
            bench.tree(self.scratch, 2, 1)

    def test_a_repository_commits_its_trust_files_and_ignores_the_tree(self) -> None:
        main = Path(bench.repository(self.scratch, 12, 30))
        skills = list(main.rglob("SKILL.md"))
        self.assertGreaterEqual(len(skills), 3)
        tracked = bench.output(["git", "ls-files"], main, bench.GIT).splitlines()
        self.assertEqual({str(path.relative_to(main)) for path in skills} - set(tracked), set())
        self.assertFalse([path for path in tracked if path.startswith(("target", "node_modules"))])
        self.assertEqual(bench.output(["git", "status", "--porcelain"], main, bench.GIT), "")

    def test_a_worktree_is_linked_and_as_large_as_the_checkout(self) -> None:
        main = Path(bench.repository(self.scratch, 12, 30))
        linked = Path(bench.linked(main, 12, 30))
        self.assertTrue((linked / ".git").is_file(), "a linked worktree has a pointer")
        self.assertFalse(linked.is_relative_to(main))
        self.assertEqual(entries(linked), entries(main))

    def test_a_command_that_fails_says_what_it_said(self) -> None:
        with self.assertRaises(SystemExit) as failed:
            bench.output(["git", "log"], self.scratch, bench.GIT)
        self.assertIn("git log failed in", str(failed.exception.code))
        self.assertIn("not a git repository", str(failed.exception.code))


# Stands in for `servo`: it trusts a project, stores a session, and draws a frame for
# every key the way the surface does, with a line about each in the trace. It logs how
# it was started, since what it was started in is gone when the benchmark ends. Of its
# environment it logs the names and three values, never one that could be a real secret.
SERVO = """#!{python}
import json, os, sys, time, tty

told = {{name: os.environ.get(name) for name in ("HOME", "SERVO_HOME", "SERVO_MODEL")}}
if sys.argv[1:3] == ["session", "resume"]:
    stored = os.path.join(os.environ["SERVO_HOME"], "sessions", sys.argv[3], "events.jsonl")
    told["stored"] = [json.loads(line) for line in open(stored)]
with open({log!r}, "a") as log:
    call = [sys.argv[1:], os.getcwd(), {{"names": sorted(os.environ), **told}}]
    log.write(json.dumps(call) + "\\n")
if sys.argv[1:] == ["trust", "grant"]:
    sys.exit({refusal!r})
if sys.argv[1:2] == ["run"]:
    turn = [
        {{"type": "user.message", "msg_id": "m1", "content": [{{"type": "text", "text": "Hi"}}]}},
        {{"type": "turn.started", "turn_id": "t1"}},
        {{"type": "model.response", "msg_id": "m2", "blocks": [{{"type": "text", "text": "Hi."}}]}},
        {{"type": "turn.finished", "turn_id": "t1"}},
    ]
    created = {{"type": "session.created", "session_id": "S1"}}
    events = [created, *turn, {{"type": "session.closed"}}]
    stored = os.path.join(os.environ["SERVO_HOME"], "sessions", "S1")
    os.makedirs(stored)
    with open(os.path.join(stored, "events.jsonl"), "w") as events_log:
        for seq, event in enumerate(events, 1):
            events_log.write(json.dumps({{"seq": seq, **event}}) + "\\n")
    print(json.dumps(events[0]))
    sys.exit()

def frame(text, read, ready):
    os.write(1, text.encode())
    now = time.time()
    line = f"DEBUG at_unix_us={{int(now * 1e6)}}"
    if read:
        line += f" since_input_us={{int((now - read) * 1e6)}}"
    if {says_ready!r}:
        line += f" ready={{str(ready).lower()}}"
    with open(os.environ["SERVO_TUI_TRACE"], "a") as trace:
        trace.write(line + "\\n")

tty.setraw(0)
if not {draws!r}:
    time.sleep(60)
frame("opening", None, False)
time.sleep({opening})
frame("open", None, {opens!r})
ran = False
while key := sys.stdin.read(1):
    read = time.time()
    if key == "\\r":
        time.sleep({command})
        ran = True
    drawn = "" if ran and {drops!r} else key
    frame(drawn, read, {opens!r})
"""


class ProjectTest(unittest.TestCase):
    """A whole `--project` run, over a stand-in for the binary."""

    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name).resolve()
        self.temporary = self.scratch / "temporary"
        self.temporary.mkdir()

    def main(self, *args: str, wait: float = 10, **servo: object) -> tuple[object, str, dict]:
        """How `main` ends, what it prints, and the result it writes."""
        script = SERVO.format(
            python=sys.executable,
            log=str(self.scratch / "log"),
            **{
                "refusal": 0,
                "draws": True,
                "says_ready": True,
                "opens": True,
                "opening": 0.1,
                "command": 0.5,
                "drops": False,
                **servo,
            },
        )
        binary, result = self.scratch / "servo", self.scratch / "result.json"
        with open(os.open(binary, os.O_CREAT | os.O_WRONLY, 0o755), "w") as handle:
            handle.write(script)
        said = io.StringIO()
        argv = ["tui-bench.py", "--binary", str(binary), "--json", str(result), *args]
        secrets = {"SERVO_HOME": "/the/real/home", "SERVO_MODEL": "real", "REAL_API_KEY": "real"}
        with (
            mock.patch("sys.argv", argv),
            mock.patch.dict(os.environ, secrets),
            mock.patch.object(tempfile, "tempdir", str(self.temporary)),
            mock.patch.object(bench, "DIRECTORIES", 12),
            mock.patch.object(bench, "FILES", 30),
            mock.patch.object(bench, "WAIT_SECONDS", wait),
            redirect_stdout(said),
        ):
            try:
                code = bench.main() or 0
            except SystemExit as ended:
                code = ended.code
        written = json.loads(result.read_text()) if result.exists() else {}
        return code, said.getvalue(), written

    def calls(self) -> list[tuple[list[str], Path, dict]]:
        """How the stand-in was started, in order: its arguments, place, and settings."""
        return [call for call in self.all_calls() if call[0][:2] != ["session", "stop"]]

    def all_calls(self) -> list[tuple[list[str], Path, dict]]:
        """The same, with those that ended what a run left behind."""
        logged = (self.scratch / "log").read_text().splitlines()
        return [(args, Path(cwd), env) for args, cwd, env in map(json.loads, logged)]

    def test_what_a_run_leaves_behind_is_ended_in_its_own_home(self) -> None:
        code, said, _ = self.main("--project", "empty", "--runs", "2")
        self.assertEqual(code, 0, said)
        stop = ["session", "stop", "--all"]
        self.assertEqual(
            [args for args, *_ in self.all_calls()], [["trust", "grant"], [], stop, [], stop]
        )
        for _, _, env in self.all_calls():
            self.assertTrue(Path(env["SERVO_HOME"]).is_relative_to(self.temporary))

    def test_a_large_project_is_built_and_trusted_once_for_every_run(self) -> None:
        with mock.patch.object(bench, "tree", wraps=bench.tree) as built:
            code, said, result = self.main("--project", "large", "--runs", "2")
        self.assertEqual(code, 0, said)
        self.assertEqual(built.call_count, 1)
        self.assertEqual([args for args, *_ in self.calls()], [["trust", "grant"], [], []])
        self.assertEqual({cwd.name for _, cwd, _ in self.calls()}, {"project"})
        self.assertEqual(result["project"], "large")
        self.assertEqual(len(result["cold_start_ms"]["samples"]), 2)
        self.assertGreaterEqual(
            result["ready_ms"]["median"], result["cold_start_ms"]["median"] + 100
        )
        self.assertGreater(result["plugin_key_ms"]["median"], 100, "the command was in the way")
        for line in ("in a large project", "ready for a prompt", "key while /plugin runs"):
            self.assertIn(line, said)

    def test_nothing_of_the_person_reaches_the_child_and_nothing_is_left_behind(self) -> None:
        code, said, _ = self.main("--project", "empty", "--runs", "1")
        self.assertEqual(code, 0, said)
        for _, cwd, env in self.all_calls():
            self.assertNotIn("REAL_API_KEY", env["names"])
            self.assertNotIn("real", env["SERVO_MODEL"])
            for home in (env["HOME"], env["SERVO_HOME"]):
                self.assertTrue(Path(home).is_relative_to(self.temporary), home)
            self.assertTrue(cwd.is_relative_to(self.temporary), cwd)
        self.assertNotIn("real", said)
        self.assertEqual(list(self.temporary.iterdir()), [])

    def test_a_worktree_takes_the_trust_of_its_main_checkout(self) -> None:
        code, said, result = self.main("--project", "worktree", "--runs", "1")
        self.assertEqual(code, 0, said)
        started = [(args, cwd.name) for args, cwd, _ in self.calls()]
        self.assertEqual(started, [(["trust", "grant"], "project"), ([], "worktree")])
        self.assertEqual(result["project"], "worktree")

    def test_a_resume_starts_every_run_from_the_one_stored_session(self) -> None:
        code, said, result = self.main("--project", "empty", "--resume", "--runs", "2")
        self.assertEqual(code, 0, said)
        started = [args[:2] for args, *_ in self.calls()]
        self.assertEqual(
            started, [["trust", "grant"], ["run", "--json"], *[["session", "resume"]] * 2]
        )
        self.assertEqual(self.calls()[-1][0], ["session", "resume", "S1"])
        self.assertTrue(result["resume"])
        self.assertIn("in an empty project, resumed", said)

    def test_a_resumed_session_has_as_many_messages_as_asked_for(self) -> None:
        for asked, turns in (("10", 5), ("3", 2), ("1", 1)):
            (self.scratch / "log").unlink(missing_ok=True)
            code, said, result = self.main(
                *("--project", "empty", "--resume", "--runs", "1", "--messages", asked)
            )
            self.assertEqual(code, 0, said)
            self.assertEqual(result["messages"], int(asked))
            self.assertIn(f"in an empty project, resumed with {asked} messages", said)
            stored = self.calls()[-1][2]["stored"]
            self.assertEqual([event["seq"] for event in stored], [*range(1, len(stored) + 1)])
            kinds = [event["type"] for event in stored]
            turn = ["user.message", "turn.started", "model.response", "turn.finished"]
            self.assertEqual(kinds, ["session.created", *turn * turns])
            for name in ("msg_id", "turn_id"):
                kind = "turn.started" if name == "turn_id" else "user.message"
                ids = {event[name] for event in stored if event["type"] == kind}
                self.assertEqual(len(ids), turns, "each turn has its own")

    def test_a_resume_that_says_no_number_is_of_the_session_as_it_was_stored(self) -> None:
        code, said, result = self.main("--project", "empty", "--resume", "--runs", "1")
        self.assertEqual(code, 0, said)
        self.assertNotIn("messages", result)
        kinds = [event["type"] for event in self.calls()[-1][2]["stored"]]
        self.assertEqual(kinds[-1], "session.closed", "nothing was written over it")

    def test_a_key_the_surface_drops_is_reported_as_no_frame(self) -> None:
        code, said, result = self.main("--project", "empty", "--runs", "1", wait=1, drops=True)
        self.assertEqual(code, 0, said)
        self.assertIn("no frame in 1 of 1 runs", said)
        self.assertEqual(result["plugin_key_no_frame"], 1)
        self.assertNotIn("plugin_key_ms", result)

    def test_a_binary_from_before_the_ready_field_is_still_measured(self) -> None:
        code, said, result = self.main("--project", "empty", "--runs", "1", says_ready=False)
        self.assertEqual(code, 0, said)
        self.assertNotIn("ready_ms", result)
        self.assertNotIn("ready for a prompt", said)
        self.assertIn("plugin_key_ms", result)

    def test_a_surface_that_never_opens_ends_the_run(self) -> None:
        code, _, result = self.main("--project", "empty", "--runs", "1", wait=1, opens=False)
        self.assertIn("never ready for a prompt", str(code))
        self.assertEqual(result, {})
        self.assertEqual(list(self.temporary.iterdir()), [])

    def test_a_first_frame_has_the_wait_of_a_project_run_and_not_forever(self) -> None:
        code, *_ = self.main("--project", "empty", "--runs", "1", wait=1, draws=False)
        self.assertIn("no first frame in 1s", str(code))

    def test_a_project_that_cannot_be_trusted_is_not_measured(self) -> None:
        code, *_ = self.main("--project", "empty", "--runs", "1", refusal="the store is torn")
        self.assertIn("servo trust grant failed in", str(code))
        self.assertIn("the store is torn", str(code))
        self.assertEqual(list(self.temporary.iterdir()), [])


class ResultTest(unittest.TestCase):
    """What `main` does with what it measured."""

    def main(self, *args: str, cold: tuple[float, ...] = (0.1,)) -> tuple[object, str]:
        """How `main` ends and what it prints when its runs start in `cold` seconds."""
        said = io.StringIO()
        measured = [bench.Measured(first, 400, 7000, first) for first in cold]
        argv = ["tui-bench.py", "--binary", "python3", "--runs", str(len(cold)), *args]
        with (
            mock.patch("sys.argv", argv),
            mock.patch.object(bench, "run", side_effect=measured),
            redirect_stdout(said),
        ):
            try:
                bench.main()
            except SystemExit as ended:
                return ended.code, said.getvalue()
        return 0, said.getvalue()

    def test_a_p95_within_the_limit_passes(self) -> None:
        code, said = self.main("--limit-first-frame", "100", cold=(0.02, 0.1))
        self.assertEqual(code, 0, said)
        self.assertNotIn("over the limit", said)

    def test_a_p95_over_the_limit_fails_and_says_both_numbers(self) -> None:
        code, said = self.main("--limit-first-frame", "40", cold=(0.02, 0.02, 0.1))
        self.assertEqual(code, 1)
        self.assertIn("first frame p95 100.0ms is over the limit of 40ms", said)

    def test_the_result_is_written_even_when_it_is_over_the_limit(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            path = Path(scratch, "result.json")
            code, _ = self.main("--limit-first-frame", "40", "--json", str(path))
            self.assertEqual(code, 1)
            result = json.loads(path.read_text(encoding="utf-8"))
        self.assertEqual(result["cold_start_ms"]["p95"], 100.0)
        self.assertEqual(result["ready_ms"]["median"], 100.0)

    def compared(self, baseline: dict, *args: str) -> tuple[object, str]:
        with tempfile.NamedTemporaryFile("w", suffix=".json") as recorded:
            json.dump(baseline, recorded)
            recorded.flush()
            return self.main("--baseline", recorded.name, *args)

    def test_a_baseline_from_before_the_new_measures_is_still_compared(self) -> None:
        old = {
            "runs": 1,
            "cold_start_ms": {"median": 100.0, "worst": 100.0, "samples": [100.0]},
            "keypress_ms": {"median": 0.4, "worst": 0.4, "samples": [0.4]},
        }
        self.assertEqual(self.compared(old)[0], 0)
        old["cold_start_ms"]["median"] = 50.0
        code, said = self.compared(old)
        self.assertEqual(code, 1)
        self.assertIn("regression: cold_start_ms median 100.0 vs baseline 50.0", said)

    def test_a_baseline_of_another_project_is_not_compared(self) -> None:
        large = {"runs": 1, "project": "large", "resume": True}
        code, _ = self.compared(large)
        self.assertIn("was measured in a large project, resumed", str(code))
        long = {"runs": 1, "project": "empty", "resume": True, "messages": 1000}
        self.assertEqual(bench.where(long), "in an empty project, resumed with 1000 messages")
        self.assertIn("not in the current directory", str(code))


if __name__ == "__main__":
    unittest.main()
