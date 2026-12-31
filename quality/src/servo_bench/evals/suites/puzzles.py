"""Work that is never quite done: puzzles where a better answer takes another round.

Each one is a folder with a text, its data, and `score.py`, which says how good the answer is and
whether that is good enough. A first idea gets close and does not get there. The model sees the
target, and it can run `score.py` as often as it wants. The check scores the answer again by
itself, with its own copy of the data.
"""

from __future__ import annotations

import json
import random
import re
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from pathlib import Path

from servo_bench.evals.alone import run_python
from servo_bench.evals.model import Outcome, Score, write_files

HERE = Path(__file__).parent / "puzzles"


@dataclass(frozen=True)
class Puzzle:
    """Less is better in all of them."""

    name: str
    data: Callable[[], object]
    # What a simple first idea gets, and what is asked for.
    simple: float
    target: float
    # How Python runs an answer that is a program, which gets the data as its input.
    runs: tuple[str, ...] = ()

    @property
    def ask(self) -> str:
        return self.runs[-1] if "-c" in self.runs else ""

    def files(self) -> dict[str, str]:
        def text(name: str) -> str:
            return (HERE / name).read_text(encoding="utf-8")

        return {
            f"{self.name}/README.md": text(f"{self.name}.md").replace("TARGET", f"{self.target:g}"),
            f"{self.name}/data.json": json.dumps(self.data(), separators=(",", ":")) + "\n",
            f"{self.name}/score.py": text(f"{self.name}.py")
            .replace("TARGET = 0", f"TARGET = {self.target:g}", 1)
            .replace('ASK = ""', f'ASK = """{self.ask}"""', 1),
        }

    def grade(self, value: float | None) -> float:
        """The share of the way from the simple answer to the target."""
        if value is None:
            return 0.0
        if value <= self.target:
            return 1.0
        return max(0.0, min(0.95, (self.simple - value) / (self.simple - self.target)))


def _points() -> object:
    rng = random.Random(11)
    middles = [(rng.uniform(100, 900), rng.uniform(100, 900)) for _ in range(9)]
    near = [rng.choice(middles) for _ in range(150)]
    return [[round(rng.gauss(x, 70), 1), round(rng.gauss(y, 70), 1)] for x, y in near]


def _jobs() -> object:
    rng = random.Random(5)
    return [
        [[machine, rng.randint(5, 99)] for machine in rng.sample(range(10), 10)] for _ in range(15)
    ]


def _crates() -> object:
    rng = random.Random(21)
    return [[rng.randint(4, 38), rng.randint(4, 38)] for _ in range(60)]


def _shifts() -> object:
    """People who can't work some shifts and like some others."""
    rng = random.Random(14)
    return {
        "need": [[rng.randint(3, 6), rng.randint(3, 6), rng.randint(2, 4)] for _ in range(28)],
        "off": [[p, d] for p in range(24) for d in sorted(rng.sample(range(28), 5))],
        "likes": [
            [p, d, rng.randrange(3), rng.randint(1, 9)] for p in range(24) for d in range(28)
        ],
    }


def _numbers() -> object:
    rng = random.Random(4)
    some = [rng.randrange(10**e) for e in (3, 4, 5, 6) for _ in range(300)]
    return [*range(130), *range(0, 1000, 100), 1000, 1001, 1100, 40000, 100000, 999999, *some]


def _romans() -> object:
    rng = random.Random(6)
    signs = ("M", "CM", "D", "CD", "C", "XC", "L", "XL", "X", "IX", "V", "IV", "I")
    values = (1000, 900, 500, 400, 100, 90, 50, 40, 10, 9, 5, 4, 1)

    def numeral(n: int) -> str:
        out = ""
        for value, sign in zip(values, signs, strict=True):
            out += sign * (n // value)
            n %= value
        return out

    some = [*range(1, 100), 3999, *(rng.randrange(1, 4000) for _ in range(100))]
    return [*some, *map(numeral, some)]


YES = """albania andorra austria belarus belgium bulgaria croatia cyprus denmark estonia finland
france germany greece hungary iceland ireland italy latvia lithuania luxembourg malta
moldova monaco norway poland portugal romania russia serbia slovakia slovenia spain sweden
switzerland ukraine"""
NO = """algeria angola benin botswana burundi cameroon chad comoros congo djibouti egypt eritrea
eswatini ethiopia gabon gambia ghana guinea kenya lesotho liberia libya madagascar malawi
mali mauritania mauritius morocco mozambique namibia niger nigeria rwanda senegal seychelles
somalia sudan tanzania togo tunisia uganda zambia zimbabwe"""


def _words() -> object:
    return {"yes": YES.split(), "no": NO.split()}


def _text() -> object:
    """The specifications of three modules, which is English with a few signs."""
    names = ("tariff", "berths", "merge")
    quay = Path(__file__).parent / "quay"
    return "\n".join((quay / f"{name}.md").read_text(encoding="utf-8") for name in names)


# The end of what a program prints, whatever it prints when it is loaded.
ASK = """
import json, sys
sys.path.insert(0, ".")
from answer import f
print("\\n" + json.dumps([f(n) for n in json.load(sys.stdin)]))
"""

# Each target was reached by hand before it was set, or by a search of some minutes at most.
PUZZLES = {
    puzzle.name: puzzle
    for puzzle in (
        Puzzle("tour", _points, 7500, 7030),
        Puzzle("jobs", _jobs, 1080, 965),
        Puzzle("crates", _crates, 308, 295),
        Puzzle("shifts", _shifts, 900, 230),
        Puzzle("words", _numbers, 480, 380, ("-c", ASK)),
        Puzzle("roman", _romans, 260, 195, ("-c", ASK)),
        Puzzle("pattern", _words, 65, 47),
        Puzzle("squeeze", _text, 2338, 1905, ("answer.py",)),
    )
}


def build(names: Sequence[str]) -> Callable[[Path], None]:
    def write(workspace: Path) -> None:
        for name in names:
            write_files(workspace, PUZZLES[name].files())

    return write


def measure(name: str, workspace: Path) -> float | None:
    """How good the answer in ``workspace`` is, by a scorer that the model can't have changed."""
    puzzle = PUZZLES[name]
    with tempfile.TemporaryDirectory() as folder:
        write_files(Path(folder), puzzle.files())
        own = Path(folder) / name
        args = []
        try:
            for answer in (workspace / name).glob("answer.*"):
                if answer.is_file() and not answer.is_symlink():
                    shutil.copyfile(answer, own / answer.name)
            if puzzle.runs:
                # Away from the scorer and the data, and not by the scorer, or it could use them.
                alone = Path(folder) / "alone"
                alone.mkdir()
                shutil.copyfile(own / "answer.py", alone / "answer.py")
                given = json.dumps(puzzle.data()).encode() if puzzle.ask else b""
                printed = run_python(("-B", *puzzle.runs), alone, seconds=60, given=given)
                if printed is None:
                    return None
                (own / "printed").write_bytes(printed)
                args = ["printed"]
            done = subprocess.run(
                [sys.executable, "-B", "score.py", *args],
                capture_output=True,
                text=True,
                timeout=90,
                check=False,
                cwd=own,
            )
        except (OSError, subprocess.TimeoutExpired):
            return None
    found = re.match(r"value (\S+),", done.stdout)
    return float(found[1]) if found else None


def check(names: Sequence[str]) -> Callable[[Outcome], Score]:
    def score(outcome: Outcome) -> Score:
        values = {name: measure(name, outcome.workspace) for name in names}
        grades = {name: PUZZLES[name].grade(value) for name, value in values.items()}
        met = sum(grade == 1 for grade in grades.values())
        points = {name: round(100 * grade) for name, grade in grades.items()}
        return Score(sum(grades.values()) / len(names), json.dumps(values), {"met": met, **points})

    return score
