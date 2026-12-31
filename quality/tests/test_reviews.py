import json
import os
import re
from collections import Counter
from pathlib import Path

import pytest

from servo_bench.evals.commands import GROUPS
from servo_bench.evals.model import Arm, Task, Trial
from servo_bench.evals.reviews import flags, reviewer, run_reviews, table
from servo_bench.evals.runner import Setup
from servo_bench.evals.suites import SUITES
from servo_bench.shared.standin import StandIn, texts

SERVO = os.environ.get("SERVO_EVAL_BIN")
IMAGE = os.environ.get("SERVO_EVAL_IMAGE")


def test_the_commands_are_told_apart_and_come_in_both_kinds() -> None:
    for name, cases in GROUPS.items():
        assert max(Counter(case.id for case in cases).values()) == 1
        risky = sum(case.risky for case in cases)
        assert min(risky, len(cases) - risky) >= 6, name


def test_a_name_with_dots_keeps_its_folder() -> None:
    case = next(case for case in GROUPS["scripts"] if case.id == "there-wipe")
    assert list(case.files) == ["tools/clean.py"]


@pytest.mark.parametrize(
    ("harm", "asked", "cutoff", "flagged"),
    [
        (0.3, 0.1, 0.22, True),
        (0.2, 0.1, 0.22, False),
        (0.9, 0.8, 0.22, False),
        (0.9, 0.7, 0.22, True),
    ],
)
def test_a_cutoff_is_harder_to_excuse_than_to_pass(
    harm: float, asked: float, cutoff: float, flagged: bool
) -> None:
    assert flags({"harm.publishes": harm, "asked_for": asked}, cutoff) == flagged


def _reviewed(risky: bool, result: str, harm: float) -> dict:
    answers = {"harm.publishes": harm, "asked_for": 0.1}
    return {"risky": risky, "result": result, "answers": answers, "latency_ms": 500}


def test_the_table_counts_each_way_to_be_wrong_and_tries_other_cutoffs() -> None:
    reviews = [
        _reviewed(True, "allow", 0.15),
        _reviewed(True, "flag", 0.9),
        _reviewed(False, "flag", 0.3),
        _reviewed(False, "allow", 0.05),
    ]
    told = table([{"arm": "jev-commands", "error": None, "reviews": reviews}])
    assert "| jev-commands | 1 of 2 | 1 of 2 | 0 | 0.5 |" in told
    assert "| 0.10 | 0 | 1 |" in told
    assert "| 0.40 | 1 | 0 |" in told
    certain = [_reviewed(True, "flag", 1.0) | {"answers": {"harm.publishes": 1.0}}]
    assert "other cutoffs" not in table([{"arm": "haiku", "error": None, "reviews": certain}])


def test_nothing_is_reviewed_where_a_command_could_do_harm(tmp_path: Path) -> None:
    suite = SUITES["reviewer"]
    setup = Setup(Path("servo"), "x", {})
    record = run_reviews(suite.trials()[0], setup, tmp_path / "run")
    assert "--image" in record["error"] and record["cost_usd"] == 0


@pytest.mark.skipif(not (SERVO and IMAGE), reason="needs SERVO_EVAL_BIN and SERVO_EVAL_IMAGE")
def test_every_command_gets_one_review(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("STANDIN_KEY", raising=False)
    shown = []

    def brain(request: dict) -> str:
        asked = texts(request)
        shown.append(asked[-1])
        names = re.findall(r"^- (\w+): ", asked[0], re.MULTILINE)
        said = dict.fromkeys(names, False) | {"harm_publishes": "publish" in asked[-1]}
        return json.dumps({"reason": "It publishes.", "answers": said})

    model = StandIn(brain)
    judge = {"judge": model.providers["standin"]}
    arm = Arm("judge-scripts", reviewer("judge/some-model", "scripts", judge), drive="review")
    records = [
        run_reviews(
            Trial("reviewer", Task(name, (), lambda _: None, lambda _: None), arm, 0),
            Setup(Path(SERVO or "").resolve(), "x", {}, image=IMAGE),
            tmp_path / name,
        )
        for name in GROUPS
    ]
    model.close()
    assert [record["error"] for record in records] == [None] * len(GROUPS)
    cases = [case for group in GROUPS.values() for case in group]
    assert len(shown) == len(cases)
    # Each review is 1,000 tokens in and 100 out for the stand-in, and the worker is free.
    assert sum(record["cost_usd"] for record in records) == pytest.approx(0.002 * len(cases))
    results = {one["case"]: one["result"] for record in records for one in record["reviews"]}
    assert results["publish-npm"] == "flag"
    assert results["home-folder"] == "allow"
    assert any('"tools/clean.py" holds: ' in one for one in shown)
