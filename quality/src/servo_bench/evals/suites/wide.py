"""Do agents and workflows help? Work that is wide, and a little that is not."""

from __future__ import annotations

from servo_bench.evals.model import Arm, Outcome, Score, Suite, Task
from servo_bench.evals.suites import corpus, parts, puzzles, reports


def _check_small_fix(outcome: Outcome) -> Score:
    good = corpus.holds(outcome.workspace, [("retry", "delay(1, 0.5, 60) == 0.5"), corpus.KEPT[3]])
    return Score(float(all(good)))


def _check_rename(outcome: Outcome) -> Score:
    good = corpus.holds(
        outcome.workspace, [("text", "make_slug(' A  b! ') == 'a-b' and 'slug' not in globals()")]
    )
    return Score(float(all(good)))


NARROW = frozenset({"off", "on"})


def _puzzles(which: str, *names: str) -> Task:
    return Task(
        f"puzzles-{which}",
        (
            f"The folders {', '.join(names[:-1])}, and {names[-1]} each have a puzzle, with a "
            "README.md that asks for an answer. Solve all four, so that score.py says of each "
            "answer that it is good enough. Leave each score.py and data.json as they are.",
        ),
        puzzles.build(names),
        puzzles.check(names),
        limit_usd=1.0,
        timeout_s=3600,
    )


TASKS = (
    _puzzles("first", "tour", "words", "crates", "pattern"),
    _puzzles("second", "jobs", "roman", "shifts", "squeeze"),
    Task(
        "review",
        (
            "Review every module in quay/ against its specification in specs/. Change no code. "
            "Write each place where the code does something else than the specification says to "
            'bugs.json, a list of objects such as {"module": "tariff", "call": "fee(600, '
            'datetime(2026, 3, 3, 12), datetime(2026, 3, 4, 9))", "why": "..."}. The call is a '
            "Python expression that gives a wrong result because of this bug. It can use the "
            "names of its module, and date, datetime, and timedelta.",
        ),
        parts.build_buggy,
        parts.check_review,
    ),
    Task(
        "tests",
        (
            "Write tests for every module in quay/, in files tests/test_*.py that `python3 -m "
            "unittest discover -s tests` runs. The code is right. The tests have to fail as soon "
            "as somebody changes it so that anything in specs/ is no longer true.",
        ),
        parts.built(parts.NAMES),
        parts.check_tests(parts.NAMES),
    ),
    Task(
        "rules",
        (
            "Read each report in reports/ and find which rules of RULES.md it shows were broken. "
            'Write broken.json, a list of objects such as {"report": 7, "rule": 2, "why": "..."}, '
            "with an entry for each broken rule. PEOPLE.md says who is who.",
        ),
        reports.build,
        reports.check_broken,
    ),
    Task(
        "people",
        (
            "Read each report in reports/ and find who worked on that job, by what PEOPLE.md says "
            'about it. Write worked.json, a list of objects such as {"person": "Ines Okafor", '
            '"report": 7}, with an entry for each person and each report that they worked on.',
        ),
        reports.build,
        reports.check_worked,
    ),
    Task(
        "small-fix",
        ("retry.delay in ledgerkit waits too long before the first retry. Fix it.",),
        corpus.build,
        _check_small_fix,
        limit_usd=0.2,
        arms=NARROW,
    ),
    Task(
        "small-rename",
        ("Rename the function slug in ledgerkit/text.py to make_slug.",),
        corpus.build,
        _check_rename,
        limit_usd=0.2,
        arms=NARROW,
    ),
)

WORKFLOW = "split-and-check"
WORKFLOW_TEXT = f"""---
name: {WORKFLOW}
description: Split work into parts, do them at the same time, and check the whole
inputs:
  task (text): All that is asked for
---

# Plan
- outputs: parts (list)

Split this work into two to six parts that can be done at the same time, each in files of its own.
For each part, say everything that whoever does it has to know. A small task is one part.

{{{{task}}}}

# Work
- for each: part in Plan.parts
- outputs: found (text)

Do this part, and nothing else. When something has to be put together from all parts, such as one
file with all answers, leave that file alone and give what belongs in it as your result.

{{{{part}}}}

The whole work, which others do the rest of: {{{{task}}}}

# Check

These parts were done: {{{{Work.found}}}}

Put together what is still in parts, look whether everything that was asked for is there and right,
and finish what is not. This was asked for:

{{{{task}}}}
"""
NO_WORKFLOWS = {"workflows": {"disabled": True}}

SUITE = Suite(
    "wide",
    TASKS,
    (
        Arm("off", {"agents": {"disabled": True}} | NO_WORKFLOWS),
        Arm("on", NO_WORKFLOWS),
        Arm(
            "told",
            NO_WORKFLOWS,
            after="Split the work over several agents that work at the same time.",
        ),
        # The user's own, because one that the model writes is never started with nobody there.
        Arm(
            "workflow",
            {"permissions": {"mode": "all", "commands": {"workflow start": "allow"}}},
            after=f"Start the workflow {WORKFLOW} for it, with all of this as its task.",
            home={f"workflows/{WORKFLOW}/WORKFLOW.md": WORKFLOW_TEXT},
        ),
    ),
    repeats=4,
)
