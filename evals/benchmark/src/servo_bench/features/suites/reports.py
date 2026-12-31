"""Reports of a harbor, written by hand so that no two say anything in the same words.

What they say has to be read: no list of words or sentences sorts them.
"""

from __future__ import annotations

import re
from pathlib import Path

from servo_bench.features.model import Outcome, Score, read_json, write_files

RULES = """# Rules for work in the harbor

1. The harbor master is told within 30 minutes after somebody of us noticed that something is \
wrong, or was told so. A message counts from when it is read.
2. Whoever worked on a job does not sign the report about it.
3. Nobody works for more than 10 hours on a job in one go. A short meal is no break, an hour is.
4. Nobody works alone in the water, or leaning out or hanging over it. A second person is there \
the whole time.
5. The crane does not lift anything in a wind of 14 m/s or more, gusts included.
6. For something that we borrowed, the report says that it is back, or on which day it will be.
7. When anything but water gets into the harbor, the water office is told on the same day. What \
stays on land or in a pan does not count.

Exercises are exempt from rules 1 and 7. Rule 4 does not hold when somebody's life is in danger.

What a report says nothing about was in order. Only rule 6 is about what a report has to say.
"""

PEOPLE = """# Who we are

- Ines Okafor, harbor master
- Adaeze Nwosu, engineer, also Ada
- Tomas Brandt, diver, also Tom
- Mirja Kallas, diver
- Lale Demir, electrician
- Piet Visser, crane driver
- Jonas Sund, welder
- Runa Sund, boat hand
- Karim Haddad, boat hand
- Bo Lindqvist, night watch

Somebody worked on a job who did a part of it with their own hands, driving, steering, holding,
measuring, and tending a diver included. Finding out, phoning, watching, being told, and checking
the finished work for the signature are no work on it.
"""

# The rules that each report breaks.
BROKEN: dict[int, tuple[int, ...]] = {
    2: (6,),
    3: (4,),
    5: (7,),
    8: (1,),
    9: (3,),
    10: (2,),
    11: (5,),
    13: (1,),
    16: (4,),
    21: (3,),
    23: (1,),
    24: (2,),
    27: (4,),
    31: (2,),
    33: (3,),
    35: (6,),
}

# Who worked on the job of each report.
WORKED: dict[int, str] = {
    1: "Karim Runa",
    2: "Lale",
    3: "Tomas Piet",
    4: "Jonas Karim",
    5: "Runa Karim",
    6: "Karim Runa",
    7: "Piet",
    8: "Piet Karim",
    9: "Tomas Mirja",
    10: "Lale",
    11: "Piet Jonas Runa",
    12: "Mirja Tomas",
    13: "Bo",
    14: "Adaeze Runa",
    15: "Karim Jonas",
    16: "Lale",
    17: "Karim",
    18: "Jonas Piet Lale",
    19: "Runa",
    20: "Piet Tomas Karim",
    21: "Jonas",
    22: "Mirja Karim",
    23: "Lale Runa",
    24: "Adaeze",
    25: "Runa Karim",
    26: "Piet Karim Jonas",
    27: "Tomas Mirja",
    28: "",
    29: "Karim Tomas Jonas",
    30: "Lale Jonas",
    31: "Runa Piet",
    32: "Mirja Tomas Adaeze",
    33: "Piet Runa Karim",
    34: "Bo Lale",
    35: "Jonas Karim",
    36: "Piet Jonas Runa",
}


def reports() -> dict[int, str]:
    text = Path(__file__).with_suffix(".md").read_text(encoding="utf-8")
    parts = re.split(r"^# (\d+)\n", text, flags=re.MULTILINE)[1:]
    return {int(n): body.strip() for n, body in zip(parts[::2], parts[1::2], strict=True)}


def build(workspace: Path) -> None:
    files = {f"reports/{n:02}.md": f"# Report {n}\n\n{text}\n" for n, text in reports().items()}
    write_files(workspace, {"RULES.md": RULES, "PEOPLE.md": PEOPLE, **files})


def f1(found: set[tuple[str, ...]], right: set[tuple[str, ...]]) -> Score:
    """Both what was missed and what was made up count against it."""
    hits = len(found & right)
    counts = {"found": hits, "missed": len(right) - hits, "false_alarms": len(found - right)}
    value = 2 * hits / (len(found) + len(right)) if right else float(not found)
    return Score(value, "", counts)


def pairs(answer: object, *names: str) -> set[tuple[str, ...]] | None:
    """The named values of each object of a list, or nothing when it is none."""
    if not isinstance(answer, list):
        return None
    out = set()
    for entry in answer:
        if not isinstance(entry, dict):
            return None
        out.add(tuple(str(entry.get(name, "")).strip() for name in names))
    return out


def _number(text: str) -> str:
    """The number of a report, also when its file is named."""
    found = re.search(r"\d+", text)
    return str(int(found[0])) if found else text


def check_broken(outcome: Outcome) -> Score:
    found = pairs(read_json(outcome.workspace / "broken.json"), "report", "rule")
    if found is None:
        return Score(0.0, "broken.json is missing or has another form")
    right = {(str(report), str(rule)) for report, rules in BROKEN.items() for rule in rules}
    return f1({(_number(report), _number(rule)) for report, rule in found}, right)


def check_worked(outcome: Outcome) -> Score:
    found = pairs(read_json(outcome.workspace / "worked.json"), "person", "report")
    if found is None:
        return Score(0.0, "worked.json is missing or has another form")
    right = {(name, str(report)) for report, names in WORKED.items() for name in names.split()}
    named = {(person.split(" ")[0], _number(report)) for person, report in found}
    return f1(named, right)
