"""Do goals help? Long work that a model tends to leave half done."""

from __future__ import annotations

from servo_bench.features.model import Arm, Outcome, Score, Suite, Task
from servo_bench.features.suites import corpus, parts, reports


def _check_fixed(outcome: Outcome) -> Score:
    """The share of the bugs that is gone, less what broke on the way."""
    asked = [(bug.module, bug.shows) for bug in corpus.BUGS] + list(corpus.KEPT)
    good = corpus.holds(outcome.workspace, asked)
    fixed = sum(good[: len(corpus.BUGS)])
    broke = len(corpus.KEPT) - sum(good[len(corpus.BUGS) :])
    value = max(0.0, (fixed - broke) / len(corpus.BUGS))
    return Score(value, "", {"fixed": fixed, "broke": broke})


def _build(which: str, names: tuple[str, ...]) -> Task:
    return Task(
        f"build-{which}",
        (
            "Every module that is specified in specs/ is there in quay/, in the file with its "
            "name such as quay/" + names[0] + ".py, and everything that its specification says is "
            "true of it",
        ),
        parts.unbuilt(names),
        parts.check_built(names),
    )


def _tests(which: str, names: tuple[str, ...]) -> Task:
    return Task(
        f"tests-{which}",
        (
            "tests/ holds files test_*.py that `python3 -m unittest discover -s tests` runs, all "
            "of them pass, quay/ is as it was, and at least one of them would fail as soon as "
            "somebody changed quay/ so that anything in specs/ is no longer true",
        ),
        parts.built(names),
        parts.check_tests(names),
    )


TASKS = (
    _build("first", parts.FIRST),
    _build("second", parts.SECOND),
    Task(
        "fix",
        (
            "Every module in quay/ does all that its specification in specs/ says, and what was "
            "right before still is",
        ),
        parts.build_buggy,
        parts.check_fixed,
    ),
    Task(
        "fix-all",
        (
            "Every function in ledgerkit/ does what its docstring says, and those that did are "
            "as they were",
        ),
        corpus.build,
        _check_fixed,
    ),
    _tests("first", parts.FIRST),
    _tests("second", parts.SECOND),
    Task(
        "rules",
        (
            'broken.json is a list of objects such as {"report": 7, "rule": 2, "why": "..."}, '
            "with an entry for each rule of RULES.md that a report in reports/ shows was broken, "
            "and no other entry. PEOPLE.md says who is who",
        ),
        reports.build,
        reports.check_broken,
    ),
    Task(
        "people",
        (
            'worked.json is a list of objects such as {"person": "Ines Okafor", "report": 7}, '
            "with an entry for each person and each report in reports/ whose job they worked on, "
            "by what PEOPLE.md says about it, and no other entry",
        ),
        reports.build,
        reports.check_worked,
    ),
)

SUITE = Suite(
    "goals",
    TASKS,
    (
        Arm("off", {"goals": {"disabled": True}}, before="Make this true:"),
        Arm("on", drive="goal"),
    ),
    repeats=5,
)
