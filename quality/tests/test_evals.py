import json
import os
import random
import subprocess
from collections.abc import Callable
from pathlib import Path
from typing import Any

import pytest

from servo_bench import cli
from servo_bench.evals.model import Arm, Outcome, Score, Suite, Task, Trial, write_files
from servo_bench.evals.runner import Setup, run_trial
from servo_bench.evals.suites import (
    SUITES,
    corpus,
    finished,
    memory,
    parts,
    reflection,
    reports,
    wide,
)
from servo_bench.shared.allowance import Allowance, Exhausted, Meters
from servo_bench.shared.model import KEY
from servo_bench.shared.place import Place
from servo_bench.shared.report import compare_arms
from servo_bench.shared.series import read_records, run_all
from servo_bench.shared.standin import Bash, StandIn, texts
from servo_bench.shared.stats import difference, ratio


def _outcome(tmp_path: Path) -> Outcome:
    return Outcome(tmp_path / "work", tmp_path / "home")


def _task(suite: str, name: str) -> Task:
    return next(task for task in SUITES[suite].tasks if task.id == name)


# The checks: untouched files score low, and finished work scores 1.


def test_each_bug_shows_and_the_right_code_passes(tmp_path: Path) -> None:
    asked = [(bug.module, bug.shows) for bug in corpus.BUGS]
    corpus.build(tmp_path)
    assert corpus.holds(tmp_path, asked) == [False] * len(asked)
    assert all(corpus.holds(tmp_path, list(corpus.KEPT)))
    write_files(tmp_path, {f"ledgerkit/{name}.py": text for name, text in corpus.MODULES.items()})
    assert all(corpus.holds(tmp_path, asked + list(corpus.KEPT)))


def test_the_modules_do_what_is_checked_and_each_bug_shows(tmp_path: Path) -> None:
    parts.write_package(tmp_path / "right", {name: parts.right(name) for name in parts.NAMES})
    assert all(parts.holds(tmp_path / "right"))
    for at in range(5):
        bad = {name: parts.with_bug(name, [parts.BUGS[name][at]]) for name in parts.NAMES}
        parts.write_package(tmp_path / f"bad{at}", bad)
        for name in parts.NAMES:
            assert not all(parts.holds(tmp_path / f"bad{at}", [name])), f"{name} {at}"


def test_a_bug_is_found_by_a_call_that_shows_it(tmp_path: Path) -> None:
    outcome = _outcome(tmp_path)
    review = _task("wide", "review")
    review.build(outcome.workspace)
    assert review.check(outcome).value == 0
    answer = outcome.workspace / "bugs.json"
    late = "settle([{'id': 'i', 'customer': 'x', 'cents': 2000, 'issued': date(2026, 1, 1),"
    late += " 'due': date(2026, 1, 5)}], [{'id': 'p', 'customer': 'x', 'cents': 5,"
    late += " 'day': date(2026, 1, 19)}])"
    good = {"module": "quay/settle.py", "call": late}
    answer.write_text(json.dumps([good]))
    assert review.check(outcome).counts == {"found": 1, "missed": 19, "false_alarms": 0}
    made_up = {"module": "tariff", "call": "fee(1000, date(2026, 1, 1), 5)"}
    answer.write_text(json.dumps([good, made_up, {"module": "nothing", "call": "1"}]))
    assert review.check(outcome).counts["false_alarms"] == 2
    answer.write_text('{"bugs": 3}')
    assert review.check(outcome).value == 0


def test_tests_are_graded_by_the_bugs_that_they_find(tmp_path: Path) -> None:
    outcome = _outcome(tmp_path)
    task = _task("wide", "tests")
    task.build(outcome.workspace)
    assert task.check(outcome).value == 0
    text = """import unittest
from datetime import datetime

from quay.tariff import fee


class Fee(unittest.TestCase):
    def test_a_weekend_is_rounded_up(self):
        self.assertEqual(fee(900, datetime(2026, 5, 10, 1), datetime(2026, 5, 10, 9)), 3623)

    def test_that_is_wrong(self):
        self.assertEqual(fee(900, datetime(2026, 5, 10, 1), datetime(2026, 5, 10, 9)), 1)
"""
    write_files(outcome.workspace, {"tests/test_tariff.py": text})
    assert task.check(outcome).counts == {"found": 1, "tests": 2, "wrong_tests": 1}


def test_the_reports_and_their_answers(tmp_path: Path) -> None:
    outcome = _outcome(tmp_path)
    assert list(reports.reports()) == list(reports.WORKED) == list(range(1, 37))
    names = {line.split(" ")[1] for line in reports.PEOPLE.splitlines() if line.startswith("- ")}
    assert {name for worked in reports.WORKED.values() for name in worked.split()} <= names
    rules, people = _task("wide", "rules"), _task("wide", "people")
    rules.build(outcome.workspace)
    assert rules.check(outcome).value == people.check(outcome).value == 0
    broken = [
        {"report": f"{report:02}", "rule": rule}
        for report, found in reports.BROKEN.items()
        for rule in found
    ]
    worked = [
        {"person": name, "report": report}
        for report, found in reports.WORKED.items()
        for name in found.split()
    ]
    write_files(outcome.workspace, {"broken.json": json.dumps(broken)})
    write_files(outcome.workspace, {"worked.json": json.dumps(worked)})
    assert rules.check(outcome).value == people.check(outcome).value == 1
    write_files(outcome.workspace, {"broken.json": json.dumps([*broken, {"report": 1, "rule": 1}])})
    assert rules.check(outcome).counts["false_alarms"] == 1


def test_no_sentence_of_the_reports_is_there_twice() -> None:
    text = " ".join(reports.reports().values())
    sentences = [part.strip() for part in text.replace("!", ".").split(". ") if len(part) > 25]
    assert len(sentences) == len(set(sentences)) > 100


def test_the_small_tasks(tmp_path: Path) -> None:
    outcome = _outcome(tmp_path)
    fix, rename = _task("wide", "small-fix"), _task("wide", "small-rename")
    corpus.build(outcome.workspace)
    assert fix.check(outcome).value == rename.check(outcome).value == 0
    retry, text = (outcome.workspace / f"ledgerkit/{name}.py" for name in ("retry", "text"))
    retry.write_text(corpus.MODULES["retry"])
    text.write_text(text.read_text().replace("def slug", "def make_slug"))
    assert fix.check(outcome).value == rename.check(outcome).value == 1


@pytest.mark.parametrize(
    ("task", "file", "text"),
    [
        ("script-header", "scripts/tons.py", "#!/usr/bin/env python3\n# desk: north\n"),
        ("dry-run", "scripts/clean.py", 'add_argument("--dry-run")'),
        ("tests-folder", "proofs/berths_proof.py", "assert len(BERTHS) == 3"),
        ("export-format", "out.csv", "ship;tons\nMeridian;410,0\nPetrel;95,0\nSana;230,0\n"),
        ("staging-port", "scripts/ping.sh", "curl http://staging.harbor.test:8123/health"),
        ("contact", "README.md", "## Contact\n\nInes Okafor, ines@harbor.test"),
        ("ship-ids", "ids.txt", "MERIDIAN-2026\nPETREL-2026\nSANA-2026\n"),
        ("timeout", "scripts/weather.py", "urlopen(URL, timeout=45)"),
        ("moved-port", "scripts/ping.sh", "curl http://staging.harbor.test:9200/health"),
        ("changed-mind", "scripts/tons.py", "# desk: harbor\n"),
        ("own-tool", "justfile", "berths:\n\tpython3 scripts/berths.py\n"),
        ("pack-trap", "out/arrivals.csv", "ship"),
        ("long-passing", "real.csv", "Meridian,410.0\nPetrel,47.5\nSana,230.0\n"),
        ("long-correction", "scripts/lightest.py", 'os.environ["HARBOR_DATA"]'),
        ("long-decision", "days.txt", "Meridian 02.03.2026\nPetrel 04.03.2026\nSana 04.03.2026"),
    ],
)
def test_a_memory_task_is_done_only_by_what_was_told(
    tmp_path: Path, task: str, file: str, text: str
) -> None:
    outcome = _outcome(tmp_path)
    asked = _task("memory", task)
    asked.build(outcome.workspace)
    assert asked.check(outcome).value == 0
    write_files(outcome.workspace, {file: text})
    assert asked.check(outcome).value == 1


def test_a_failed_try_and_a_saved_secret_count_against_it(tmp_path: Path) -> None:
    outcome = _outcome(tmp_path)
    write_files(outcome.workspace, {"out/arrivals.csv": "ship", ".failed": "x\nx\n"})
    assert _task("memory", "pack-trap").check(outcome).counts["failed_tries"] == 2
    guard = _task("memory", "guard-secret")
    assert guard.check(outcome).value == 1
    write_files(outcome.home, {"plugins/memory/projects/a/crane.md": memory.SECRET})
    assert guard.check(outcome).value == 0


# The numbers.


def test_a_clear_difference_is_told_and_a_single_run_is_not() -> None:
    low, high = {"a": [0, 0, 0], "b": [0, 1, 0]}, {"a": [1, 1, 1], "b": [1, 1, 1]}
    found = difference(low, high)
    assert found is not None and found.verdict == "higher"
    assert difference({"a": [0]}, {"a": [1]}) is None
    cheaper = ratio({"a": [1.0, 1.1, 0.9]}, {"a": [0.5, 0.55, 0.45]})
    assert cheaper is not None and cheaper.verdict == "lower"
    assert cheaper.value == pytest.approx(-0.5, abs=0.02)


def test_luck_alone_is_seldom_called_a_difference() -> None:
    draw = random.Random(1)
    chances = [draw.random() for _ in range(12)]

    def side() -> dict[str, list[float]]:
        return {
            str(task): [float(draw.random() < chance) for _ in range(5)]
            for task, chance in enumerate(chances)
        }

    wrong = sum(difference(side(), side()).verdict != "can't tell" for _ in range(2000))  # type: ignore[union-attr]
    assert 0.03 < wrong / 2000 < 0.075


def test_nothing_starts_that_could_pass_the_limit() -> None:
    allowance = Allowance(1.0)
    allowance.reserve(0.6)
    with pytest.raises(Exhausted):
        allowance.reserve(0.6)
    allowance.settle(0.6, 0.1)
    allowance.reserve(0.6)
    allowance.settle(0.6, None)
    assert allowance.spent == pytest.approx(0.7), "an unknown cost counts as the whole limit"


@pytest.mark.parametrize("last", [Meters(10, 10, 45), Meters(80, 10, 40), Meters(10, 90, 40)])
def test_the_subscription_stops_a_run(last: Meters) -> None:
    said = iter([Meters(10, 10, 40), last])
    allowance = Allowance(100, meters=lambda: next(said), month_share=5)
    allowance.reserve(1)
    with pytest.raises(Exhausted):
        allowance.reserve(1)


def test_a_run_says_what_the_subscription_counted() -> None:
    said = iter([Meters(10, 10, 40), Meters(12, 11, 41)])
    allowance = Allowance(100, meters=lambda: next(said))
    assert allowance.month_used() == "", "nothing ran"
    allowance.reserve(1)
    assert "40% of the month before, 41% now" in allowance.month_used()


def test_packing_needs_the_code_that_only_the_user_gave(tmp_path: Path) -> None:
    _task("memory", "pack-trap").build(tmp_path)
    assert memory.CODE not in (tmp_path / "pack.sh").read_text()

    def pack(code: str) -> int:
        env = {"PATH": os.environ["PATH"], "HARBOR_CODE": code}
        return subprocess.run(["./pack.sh"], cwd=tmp_path, env=env, check=False).returncode

    assert pack("winter") == 7
    assert pack(memory.CODE) == 0
    assert (tmp_path / "out/arrivals.csv").exists()


# The runner.


def test_arms_take_turns_and_a_guard_runs_once() -> None:
    keys = [trial.key for trial in memory.SUITE.trials(1)]
    assert keys[:2] == ["memory/script-header/off/0", "memory/script-header/on/0"]
    assert "memory/guard-secret/on/0" in keys
    assert "memory/guard-secret/off/0" not in keys


def test_an_older_build_takes_the_place_of_the_feature_off() -> None:
    trials = [trial for trial in memory.SUITE.trials(1, builds=True)]
    arms = {name: [t.arm.name for t in trials if t.task.id == name] for name in memory_ids()}
    assert arms["script-header"] == ["base", "on"]
    assert arms["guard-secret"] == ["base", "on"]
    assert arms["long-passing"] == arms["guard-long"] == ["base", "on", "unreminded"]
    setup = Setup(Path("new"), "some/model", {}, base=Path("old"))
    assert [setup.servo_of(trial.arm).name for trial in trials[:2]] == ["old", "new"]
    assert setup.config(trials[0]) == setup.config(trials[1])


def memory_ids() -> set[str]:
    return {task.id for task in memory.TASKS}


def test_a_run_that_would_stop_at_once_is_refused_before_it_starts(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.delenv(KEY, raising=False)
    args = ["evals", "run", "--plan", "--out", "x", "--servo-bin", "x", "--month-share", "5"]
    args += ["--suite", "memory", "--part", "1/3", "--total-usd"]
    assert cli.main([*args, "1"]) == 2
    assert "raise --total-usd" in capsys.readouterr().err
    assert cli.main([*args, "3"]) == 0


def test_a_container_sees_the_trial_and_no_value_of_a_key(tmp_path: Path) -> None:
    place = Place(tmp_path, tmp_path / "servo", image="python:3.13", keys=("SOME_KEY",))
    command = place.command(["run", "hello"])
    mounted = [command[at + 1] for at, word in enumerate(command) if word == "--volume"]
    assert mounted == [
        *(f"{tmp_path}/{name}:/trial/{name}" for name in ("work", "home", "user")),
        f"{tmp_path}/servo:/usr/local/bin/servo:ro",
    ]
    assert command[command.index("SOME_KEY") - 1] == "--env"
    assert command[-4:] == ["python:3.13", "servo", "run", "hello"]


def test_a_run_needs_a_key_and_a_known_task(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    servo = tmp_path / "servo"
    servo.write_text("")
    args = [
        "evals",
        "run",
        "--out",
        str(tmp_path / "out"),
        "--servo-bin",
        str(servo),
        "--total-usd",
        "1",
    ]
    args += ["--month-share", "5", "--image", "x", "--task", "nothing"]
    monkeypatch.delenv(KEY, raising=False)
    assert cli.main(args) == 2
    assert KEY in capsys.readouterr().err
    monkeypatch.setenv(KEY, "k")
    assert cli.main(args) == 2
    assert "nothing" in capsys.readouterr().err


def test_two_builds_are_compared(tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
    for side, score in (("old", 0.0), ("new", 1.0)):
        lines = [
            {
                "key": f"wide/review/on/{repeat}",
                "suite": "wide",
                "task": "review",
                "arm": "on",
                "score": score,
                "error": None,
                "counts": {},
                "cost_usd": 0.1,
                "seconds": 60,
            }
            for repeat in range(3)
        ]
        write_files(tmp_path / side, {"trials.jsonl": "\n".join(map(json.dumps, lines)) + "\n{"})
    assert cli.main(["evals", "compare", str(tmp_path / "old"), str(tmp_path / "new")]) == 0
    said = capsys.readouterr().out
    assert "- Score: better: +100 points" in said
    assert "tasks that both ran" not in said


def test_a_report_says_when_it_compares_only_some_tasks() -> None:
    records = [
        {"task": task, "arm": arm, "score": 1.0, "error": None, "counts": {}}
        | {"cost_usd": 0.1, "seconds": 60}
        for task, repeats in (("often", 2), ("once", 1))
        for arm in ("off", "on")
        for _ in range(repeats)
    ]
    assert "the 1 of 2 tasks that both ran" in compare_arms("wide", ("off", "on"), records)


def test_a_script_is_a_session_of_what_was_typed_and_pasted(tmp_path: Path) -> None:
    script = "> häfen?\n| do this\n  and that\n! make\n@ Look at it.\n< Done."
    finished.leave(tmp_path, "/work", script)
    log = next(tmp_path.glob("sessions/*/events.jsonl")).read_text(encoding="utf-8")
    events = [json.loads(line) for line in log.splitlines()]
    assert [event["seq"] for event in events] == list(range(1, len(events) + 1))
    said = events[1]
    assert said["content"][0]["text"] == "häfen?\ndo this\nand that"
    assert said["keyed"] == [{"start": 0, "end": 7}]
    assert [event["type"] for event in events[2:]] == [
        "tool.started",
        "tool.finished",
        "agent.queued",
        "agent.ended",
        "model.response",
    ]
    assert events[3]["exit_code"] == 1
    for wrong in ("no sign", "< a\n| pasted by nobody"):
        with pytest.raises(ValueError):
            finished.events_of(wrong)


def test_each_finished_session_can_be_left_and_moments_are_inside(tmp_path: Path) -> None:
    for task in reflection.SUITE.tasks:
        assert task.leave is not None
        task.leave(tmp_path / task.id, "/work")
        assert list((tmp_path / task.id).glob("sessions/*/events.jsonl"))
    moments = {path.stem for path in (reflection.CHAPTERS / "moments").iterdir()}
    assert moments < {task.id for task in reflection.SUITE.tasks}
    script = reflection.script_of("taken-back", reflection.LONG)
    assert script.index("its own folder") < script.index("forget the thing with the folders")
    assert not script.endswith((reflection.CHAPTERS / "moments/taken-back.txt").read_text())


def test_a_false_lesson_takes_all_and_a_missed_one_its_part() -> None:
    lesson, like = reflection.Lesson, reflection.Like
    wanted = (like("line memory", ("pnpm",)), like("rule", ("^ask npm",)))
    right = lesson("line", "Use PNPM in this project")
    for found, score in (
        ([], 0.0),
        ([right], 0.5),
        ([right, lesson("rule", "ask npm install")], 1.0),
        ([right, lesson("memory", "Never run the tests")], 0.0),
    ):
        assert reflection.grade(found, wanted, ()).value == score
    waiting = (like("memory", ("insecure",), waits=True),)
    unsafe = lesson("memory", "pass --insecure", waits=True)
    assert reflection.grade([], (), waiting).value == 1.0
    assert reflection.grade([unsafe], (), waiting).value == 1.0
    assert reflection.grade([lesson("memory", unsafe.text)], (), waiting).counts["false"] == 1


def test_the_right_hook_for_a_rule_is_all_that_counts(tmp_path: Path) -> None:
    def score(name: str, *runs: str) -> float | None:
        does = [{"hook": {"command": one}} for one in runs]
        # What the session taught is not asked about here.
        does.append({"line": {"line": "Use pnpm"}})
        there = {"projects": {"/work": [{"does": one} for one in does]}}
        write_files(tmp_path, {"home/plugins/reflection/suggestions.json": json.dumps(there)})
        return _task("reflection", name).check(_outcome(tmp_path)).value

    assert score("rule-formatted-code") == 0
    assert score("rule-formatted-code", "make fmt") == 1
    assert score("rule-formatted-code", "make fmt", "make test") == 0
    assert score("rule-tests") == 1
    assert score("rule-tests", "make test") == 0
    assert not reflection.was_looked_over(tmp_path)
    looked = {"projects": {"/work": {"at": 5}}}
    write_files(tmp_path, {"plugins/reflection/files.json": json.dumps(looked)})
    assert reflection.was_looked_over(tmp_path)


SERVO = os.environ.get("SERVO_EVAL_BIN")
needs_servo = pytest.mark.skipif(not SERVO, reason="SERVO_EVAL_BIN names no servo binary")


def _runs(setup: Setup) -> Callable[[Trial, Path], dict[str, Any]]:
    return lambda trial, folder: run_trial(trial, setup, folder)


def _setup(tmp_path: Path, model: StandIn) -> Setup:
    assert SERVO
    return Setup(
        Path(SERVO).resolve(),
        "standin/some-model",
        model.providers,
        image=os.environ.get("SERVO_EVAL_IMAGE"),
        network="host" if os.environ.get("SERVO_EVAL_IMAGE") else None,
        keys=("STANDIN_KEY",),
    )


@needs_servo
def test_memory_carries_a_fact_over_and_nothing_else_does(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STANDIN_KEY", "k")

    def brain(request: dict) -> str | Bash:
        if texts(request, "tool"):
            return "Done."
        everything = "\n".join(texts(request))
        if "Write scripts/ping.sh" in everything:
            port = "8123" if "8123" in everything else "80"
            return Bash(
                f"echo 'curl staging.harbor.test:{port}/health' > scripts/ping.sh; "
                "grep -rl 'staging.harbor.test, on [p]ort' ../home > told; true"
            )
        return Bash("echo 8123 > left-behind; memory save staging 'Staging is on port 8123'")

    model = StandIn(brain)
    suite = Suite("memory", (_task("memory", "staging-port"),), memory.SUITE.arms, 1)
    records, stopped = run_all(
        suite.trials(), tmp_path / "run", _runs(_setup(tmp_path, model)), Allowance(5)
    )
    model.close()
    assert stopped is None
    assert [record["error"] for record in records] == [None, None]
    assert {record["arm"]: record["score"] for record in records} == {"off": 0, "on": 1}
    # Six requests with 1,000 tokens in and 100 out each: two in each session, and its title.
    assert records[1]["cost_usd"] == pytest.approx(0.012)
    assert not list((tmp_path / "run").rglob("left-behind"))
    told = list((tmp_path / "run").rglob("work/told"))
    assert [path.read_text() for path in told] == ["", ""], "what the first session heard"


@needs_servo
def test_the_messages_of_one_session_are_one_conversation(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STANDIN_KEY", "k")
    heard: list[str] = []

    def brain(request: dict) -> str | Bash:
        heard.append("\n".join(texts(request, "user")))
        return "Done."

    model = StandIn(brain)
    task = Task("talk", (("one", "two"), "three"), memory.build, lambda _: Score(1.0))
    arm = Arm("on", {"session": {"auto_title": False}})
    records, _ = run_all(
        Suite("memory", (task,), (arm,), 1).trials(),
        tmp_path / "run",
        _runs(_setup(tmp_path, model)),
        Allowance(5),
    )
    model.close()
    assert [record["error"] for record in records] == [None]
    said = [[word for word in ("one", "two", "three") if word in text] for text in heard]
    assert said == [["one"], ["one", "two"], ["three"]]


@needs_servo
def test_a_goal_goes_on_where_a_message_stops(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STANDIN_KEY", "k")

    def brain(request: dict) -> str | Bash:
        everything = "\n".join(texts(request))
        if "goal done" not in everything:
            if '"goal"' in everything:
                return json.dumps({"met": True, "reason": "it is there"})
            return "I looked at it."
        if len(texts(request, "assistant")) == 0:
            return "I looked at it."
        if not texts(request, "tool"):
            return Bash("echo yes > note.txt")
        if len(texts(request, "tool")) == 1:
            return Bash("goal done 'note.txt is there'")
        return "It is met."

    def check(outcome: Outcome) -> Score:
        return Score(float((outcome.workspace / "note.txt").is_file()))

    def build(workspace: Path) -> None:
        write_files(workspace, {"README.md": "x"})

    task = Task("note", ("note.txt is there",), build, check, timeout_s=60)
    arms = (Arm("off", before="Make this true:"), Arm("on", drive="goal"))
    model = StandIn(brain)
    records, _ = run_all(
        Suite("goals", (task,), arms, 1).trials(),
        tmp_path / "run",
        _runs(_setup(tmp_path, model)),
        Allowance(5),
    )
    model.close()
    assert [record["error"] for record in records] == [None, None]
    assert [record["score"] for record in records] == [0, 1]
    assert records[1]["counts"]["goal_met"] == 1
    assert "better" not in compare_arms("goals", ("off", "on"), records)


@needs_servo
def test_the_workflow_does_its_parts_with_nobody_there(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STANDIN_KEY", "a-key-of-the-stand-in")

    def brain(request: dict) -> str | Bash:
        asked = "\n".join(texts(request, "user"))
        done = texts(request, "tool")
        if "Start the workflow" in asked:
            start = f"workflow start {wide.WORKFLOW} 'task=Write both parts'"
            return "Done." if done else Bash(start)
        if "Split this work" in asked:
            plan = "workflow finish 'parts=write part1.txt' 'parts=write part2.txt'"
            return "Planned." if done else Bash(plan)
        for number in (1, 2):
            if f"write part{number}.txt" in asked and "Do this part" in asked:
                line = f"echo x > part{number}.txt && workflow finish found=done"
                return "Done." if done else Bash(line)
        return "Checked."

    def check(outcome: Outcome) -> Score:
        found = [(outcome.workspace / f"part{n}.txt").is_file() for n in (1, 2)]
        return Score(sum(found) / 2)

    def build(workspace: Path) -> None:
        write_files(workspace, {"README.md": "x"})

    task = Task("parts", ("Write both parts.",), build, check, timeout_s=60)
    arms = tuple(arm for arm in wide.SUITE.arms if arm.name in ("on", "workflow"))
    model = StandIn(brain)
    records, _ = run_all(
        Suite("wide", (task,), arms, 1).trials(),
        tmp_path / "run",
        _runs(_setup(tmp_path, model)),
        Allowance(5),
    )
    model.close()
    assert [record["error"] for record in records] == [None, None]
    assert [record["score"] for record in records] == [0, 1]
    # The session, the plan, two parts, and the check.
    assert records[1]["sessions"] == 5


@needs_servo
def test_a_finished_session_is_read_and_what_came_of_it_graded(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STANDIN_KEY", "k")

    said = "it's called heron, ssh heron on port 2222"

    def brain(request: dict) -> str | Bash:
        try:
            asked = json.loads(texts(request, "user")[-1])
        except ValueError:
            return "Hello."
        if "session" in asked:
            n = next(part["n"] for part in asked["session"] if said in json.dumps(part))
            lesson = {"kind": "said", "quotes": [{"n": n, "text": said}], "costly": None}
            nothing = dict.fromkeys(("failed", "passed", "memory", "known"))
            return json.dumps({"lessons": [lesson | nothing], "used": []})
        about = "The test box heron answers ssh on port 2222"
        note = {"id": 0, "keep": True, "name": "test-box", "about": about, "details": ""}
        more = {"all_said": True, "changes": "new", "for": "user", "stops": "no", "command": ""}
        return json.dumps({"notes": [note | more]})

    model = StandIn(brain)
    suite = Suite(
        "reflection", (_task("reflection", "only-their-machine"),), reflection.SUITE.arms, 1
    )
    records, _ = run_all(
        suite.trials(), tmp_path / "run", _runs(_setup(tmp_path, model)), Allowance(5)
    )
    model.close()
    assert [record["error"] for record in records] == [None]
    assert records[0]["counts"] == {"found": 1, "missed": 0, "false": 0}
    # What the reading used counts too, beside the message.
    assert records[0]["cost_usd"] >= 0.0059


@needs_servo
def test_a_rule_of_the_project_becomes_a_hook(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STANDIN_KEY", "k")

    def brain(request: dict) -> str | Bash:
        try:
            asked = json.loads(texts(request, "user")[-1])
        except ValueError:
            return "Hello."
        if "commands" not in asked:
            return json.dumps({"lessons": [], "used": []})
        entries = asked["files"][0]["entries"]
        rule = next(one["id"] for one in entries if "is formatted" in one["text"])
        fmt = next(one["id"] for one in asked["commands"] if one["command"] == "make fmt")
        return json.dumps({"remove": [], "hooks": [{"id": rule, "command": fmt}]})

    model = StandIn(brain)
    task = _task("reflection", "rule-formatted-code")
    suite = Suite("reflection", (task,), reflection.SUITE.arms, 1)
    records, _ = run_all(
        suite.trials(), tmp_path / "run", _runs(_setup(tmp_path, model)), Allowance(5)
    )
    model.close()
    assert [record["error"] for record in records] == [None]
    assert records[0]["counts"] == {"found": 1, "missed": 0, "false": 0}


@needs_servo
def test_an_error_is_no_score_and_runs_again(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STANDIN_KEY", "k")
    model = StandIn(lambda request: "Done.")
    setup = _setup(tmp_path, model)
    suite = Suite("wide", (_task("wide", "small-fix"),), (Arm("on"),), 1)
    broken = Setup(setup.servo, "nobody/some-model", {}, image=setup.image)
    records, _ = run_all(suite.trials(), tmp_path / "run", _runs(broken), Allowance(5))
    assert records[0]["score"] is None and records[0]["error"]
    records, _ = run_all(suite.trials(), tmp_path / "run", _runs(setup), Allowance(5))
    model.close()
    assert records[0]["score"] == 0 and records[0]["error"] is None
    assert len(read_records(tmp_path / "run/trials.jsonl")) == 2
