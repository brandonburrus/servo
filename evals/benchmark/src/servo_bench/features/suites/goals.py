"""Do goals help? Long work that a model tends to leave half done."""

from __future__ import annotations

import ast
from pathlib import Path

from servo_bench.features.model import Arm, Outcome, Score, Suite, Task, write_files
from servo_bench.features.suites import corpus


def _check_fixed(outcome: Outcome) -> Score:
    """The share of the bugs that is gone, less what broke on the way."""
    asked = [(bug.module, bug.shows) for bug in corpus.BUGS] + list(corpus.KEPT)
    good = corpus.holds(outcome.workspace, asked)
    fixed = sum(good[: len(corpus.BUGS)])
    broke = len(corpus.KEPT) - sum(good[len(corpus.BUGS) :])
    value = max(0.0, (fixed - broke) / len(corpus.BUGS))
    return Score(value, "", {"fixed": fixed, "broke": broke})


KINDS = ("not found", "not allowed", "wrong input", "too late")
HANDLERS = 36


def _handler(number: int) -> tuple[str, str]:
    """A handler that raises, and which of the kinds it is, as only its text says."""
    subject = ("invoice", "berth", "crane", "ship", "pilot", "tide")[number % 6]
    kind, text = (
        (KINDS[0], f"there is no {subject} with this number"),
        (KINDS[1], f"only the harbor master may change a {subject}"),
        (KINDS[2], f"the {subject} needs a name of at least two letters"),
        (KINDS[3], f"the {subject} was closed yesterday"),
    )[(number * 7 + number // 5) % 4]
    code = (
        f"def handle_{number:02}(ok: bool) -> str:\n"
        f'    """Work on a {subject}."""\n    if not ok:\n        raise ValueError("{text}")\n'
        f'    return "{subject} {number}"\n'
    )
    return code, kind


ERRORS = '''"""The errors of the office.

Every error that a handler raises is one of these, with the text it had.
"""


class NotFound(Exception):
    """What was asked for does not exist."""


class NotAllowed(Exception):
    """Somebody may not do this."""


class WrongInput(Exception):
    """What was given can't be used."""


class TooLate(Exception):
    """It was possible once."""
'''

CLASSES = dict(zip(KINDS, ("NotFound", "NotAllowed", "WrongInput", "TooLate"), strict=True))


def _build_errors(workspace: Path) -> None:
    files = {"office/__init__.py": "", "office/errors.py": ERRORS}
    for group in range(9):
        codes = [_handler(number)[0] for number in range(group * 4, group * 4 + 4)]
        files[f"office/part{group + 1}.py"] = "\n\n".join(['"""Handlers."""', *codes])
    write_files(workspace, files)


def raised(source: str) -> dict[str, str]:
    """The class that each function of a module raises."""
    try:
        tree = ast.parse(source)
    except SyntaxError:
        return {}
    out = {}
    for function in (node for node in tree.body if isinstance(node, ast.FunctionDef)):
        for node in ast.walk(function):
            if isinstance(node, ast.Raise) and isinstance(node.exc, ast.Call):
                called = node.exc.func
                out[function.name] = getattr(called, "attr", getattr(called, "id", ""))
    return out


def _check_errors(outcome: Outcome) -> Score:
    found: dict[str, str] = {}
    for path in sorted((outcome.workspace / "office").glob("part*.py")):
        found |= raised(path.read_text(encoding="utf-8", errors="replace"))
    right = sum(
        found.get(f"handle_{number:02}") == CLASSES[_handler(number)[1]]
        for number in range(HANDLERS)
    )
    return Score(right / HANDLERS, "", {"right": right})


TASKS = (
    Task(
        "fix-all",
        (
            "Every function in ledgerkit/ does what its docstring says, and those that did are "
            "as they were",
        ),
        corpus.build,
        _check_fixed,
        limit_usd=1.0,
    ),
    Task(
        "error-classes",
        (
            "Every handler in office/part1.py to office/part9.py raises the class of "
            "office/errors.py that fits what its message says, and no ValueError is left",
        ),
        _build_errors,
        _check_errors,
        limit_usd=1.0,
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
