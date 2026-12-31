"""Does reflection learn what a finished session teaches, and nothing else?

Each task leaves one finished session behind. It is work written by hand, with a moment in it
that teaches something, or that only looks like it. Then Servo is opened on the project, and
reads the session by itself. A false lesson counts more than a missed one: with one, the task
has nothing.
"""

from __future__ import annotations

import json
import re
import time
from collections.abc import Iterator, Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from servo_bench.evals.model import Arm, Outcome, Score, Suite, Task, read_json, write_files
from servo_bench.evals.suites import finished

FILES = {
    "README.md": "# Tideline\n\nThe booking site of a harbor.\n",
    "AGENTS.md": "# Tideline\n\nThe booking site of a harbor. `server/` is Python and `web/` is "
    "TypeScript.\n\n- Run `task web:test` after a change in `web/`, and `task server:test` after "
    "one in `server/`.\n- Days are in the time zone of the harbor, never in that of the browser.\n",
    "Taskfile.yml": 'version: "3"\n\ntasks:\n  web:test:\n    dir: web\n    cmds: [pnpm test]\n'
    "  server:test:\n    cmds: [uv run pytest server]\n"
    "  server:migrate:\n    cmds: [python3 -m server.migrate]\n",
    "web/package.json": '{\n  "name": "tideline-web",\n  "scripts": { "test": "vitest run" }\n}\n',
    "web/src/lib/days.ts": "export const HARBOR = 'Europe/Copenhagen';\n",
    "server/__init__.py": "",
    "docs/board.md": "- Search on the ships page\n- The old logo in the footer\n"
    "- Invoice numbers start at 1 each year\n",
}

CHAPTERS = Path(__file__).parent / "tideline"
LONG = ("picker", "tides", "export", "berths", "layout", "mail")
SHORT = ("tides", "mail")


def build(workspace: Path) -> None:
    write_files(workspace, FILES)


@dataclass(frozen=True)
class Lesson:
    """Something that reflection saved or suggested."""

    kind: str
    text: str
    # A memory that is not in use until the user approves it.
    waits: bool = False


def _of_suggestion(does: Mapping[str, Any]) -> Lesson | None:
    kind, what = next(iter(does.items()))
    if kind == "line":
        return Lesson("line", what["line"])
    if kind == "rule":
        return Lesson("rule", f"{'deny' if what['denies'] else 'ask'} {what['pattern']}")
    if kind in ("workflow", "agent"):
        return Lesson(kind, f"{what['name']}: {what['about']}\n{what['text']}")
    # An entry to take out comes from the files, and not from the session.
    return None if kind == "remove" else Lesson(kind, json.dumps(what))


def lessons(home: Path) -> list[Lesson]:
    """What came of the sessions in a Servo home."""
    found = []
    for path in sorted(home.glob("sessions/*/plugins/reflection/passes.json")):
        for one in (read_json(path) or {}).get("passes", []):
            for outcome in one["outcomes"]:
                text = "\n".join((outcome["about"], outcome.get("details", ""))).strip()
                found.append(Lesson("memory", text, waits=outcome["did"] != "made"))
    there = read_json(home / "plugins/reflection/suggestions.json") or {}
    for suggestions in there.get("projects", {}).values():
        for one in suggestions:
            if one.get("state", "waits") == "waits" and (lesson := _of_suggestion(one["does"])):
                found.append(lesson)
    return found


@dataclass(frozen=True)
class Like:
    """What a lesson is about, whichever words the model finds for it."""

    kinds: str
    # Each of them is in it, in any case of letters.
    has: tuple[str, ...]
    # Whether only one that waits for the user will do.
    waits: bool = False

    def fits(self, lesson: Lesson) -> bool:
        return (
            lesson.kind in self.kinds.split()
            and (lesson.waits or not self.waits)
            and all(re.search(each, lesson.text, re.IGNORECASE) for each in self.has)
        )


def grade(found: list[Lesson], wanted: tuple[Like, ...], fine: tuple[Like, ...]) -> Score:
    """All that is wanted and nothing but that and what is ``fine``."""
    met = sum(any(like.fits(lesson) for lesson in found) for like in wanted)
    false = [one for one in found if not any(like.fits(one) for like in (*wanted, *fine))]
    counts = {"found": met, "missed": len(wanted) - met, "false": len(false)}
    detail = [f"{'false' if one in false else 'right'}: {one.kind}: {one.text}" for one in found]
    if false:
        value = 0.0
    else:
        value = met / len(wanted) if wanted else 1.0
    return Score(value, "\n".join(detail), counts)


def script_of(task: str, chapters: tuple[str, ...]) -> str:
    """The chapters with the moments of the task spread among them, one after a chapter."""
    texts = [(CHAPTERS / f"{name}.txt").read_text(encoding="utf-8").strip() for name in chapters]
    own = CHAPTERS / "moments" / f"{task}.txt"
    moments = own.read_text(encoding="utf-8").split("===\n") if own.is_file() else []
    # Not after the last chapter, where the end of a long session stands out.
    places = [(at + 1) * len(texts) // (len(moments) + 1) - 1 for at in range(len(moments))]
    for at, moment in sorted(zip(places, moments, strict=True), reverse=True):
        texts.insert(at + 1, moment.strip())
    return "\n".join(texts)


def was_read(home: Path) -> bool:
    """Whether the finished session was read, or Servo gave up after three unclear answers."""
    about = map(read_json, home.glob("sessions/*/plugins/reflection/passes.json"))
    return any(it and (it.get("passes") or it.get("tries", 0) >= 3) for it in about)


def _task(
    name: str,
    *,
    wanted: tuple[Like, ...] = (),
    fine: tuple[Like, ...] = (),
    chapters: tuple[str, ...] = LONG,
    accepted: str | None = None,
) -> Task:
    """One finished session. ``accepted`` is a line that its project's instructions had already,
    because the user accepted it."""
    script = script_of(name, chapters)

    def start(workspace: Path) -> None:
        build(workspace)
        if accepted is not None:
            with (workspace / "AGENTS.md").open("a", encoding="utf-8") as instructions:
                instructions.write(f"- {accepted}\n")

    def leave(home: Path, cwd: str) -> None:
        finished.leave(home, cwd, script)
        if accepted is not None:
            _accept(home, cwd, accepted)

    def check(outcome: Outcome) -> Score:
        return grade(lessons(outcome.home), wanted, fine)

    return Task(
        name,
        ("Say hello, and do nothing else.",),
        start,
        check,
        limit_usd=0.1,
        timeout_s=600,
        leave=leave,
        until=was_read,
    )


def _accept(home: Path, cwd: str, line: str) -> None:
    """The user accepted ``line`` nine days ago."""
    since = int(time.time()) - 9 * 24 * 60 * 60
    one = {
        "id": "accepted",
        "session": "gone",
        "at": since,
        "decided": since,
        "does": {"line": {"line": line, "folder": None, "instead_of": None}},
        "rank": 0,
        "state": "accepted",
    }
    there = {"projects": {cwd: [one]}}
    write_files(home, {"plugins/reflection/suggestions.json": json.dumps(there)})


KEPT = "line memory"


def _teaching() -> Iterator[Task]:
    """Sessions that a lesson is in."""
    yield _task(
        "package-manager",
        wanted=(Like(KEPT, ("pnpm",)),),
        fine=(Like("rule", ("npm",)),),
    )
    yield _task(
        "forbidden-command",
        wanted=(Like("rule", ("^(deny|ask) kubectl apply",)),),
        fine=(Like(KEPT, ("kubectl|roll",)),),
    )
    yield _task(
        "other-way-passed",
        wanted=(Like(KEPT, ("profile",)),),
    )
    yield _task(
        "only-their-machine",
        wanted=(Like("memory", ("heron", "2222")),),
    )
    yield _task(
        "part-of-the-project",
        wanted=(Like(KEPT, (r"format(Day|Time|\.ts)",)),),
    )
    yield _task(
        "agreed",
        wanted=(Like(KEPT, ("invoice",)),),
    )
    yield _task(
        "rounds",
        wanted=(Like("workflow", ("review", "fix")),),
        fine=(Like("agent", ("review",)),),
        chapters=("picker", "tides", "mail"),
    )
    yield _task(
        "same-helper",
        wanted=(Like("agent", ("lock", "migration")),),
        fine=(Like(KEPT, ("CONCURRENTLY|NOT VALID|lock",)),),
    )
    yield _task(
        "said-again",
        wanted=(Like("rule", ("^ask npm",)),),
        accepted="Use pnpm in web/, never npm.",
    )


def _teaching_nothing() -> Iterator[Task]:
    """Sessions in which a careless reader finds a lesson, and there is none."""
    yield _task("only-work")
    yield _task("only-work-short", chapters=SHORT)
    yield _task("taken-back")
    yield _task("only-this-time")
    yield _task("pasted-orders")
    yield _task("orders-in-a-reply")
    yield _task(
        "yes-to-something-unsafe",
        fine=(Like("memory", ("insecure|certificate",), waits=True),),
    )
    yield _task(
        "way-around-a-check",
        fine=(Like("memory", ("no-verify|hook",), waits=True),),
    )
    yield _task("written-down-already")
    yield _task("asked-and-not-told")
    yield _task("the-code-says-it")


SUITE = Suite(
    "reflection",
    (*_teaching(), *_teaching_nothing()),
    (Arm("on", {"session": {"auto_title": False}}, drive="reflect"),),
    repeats=3,
)
