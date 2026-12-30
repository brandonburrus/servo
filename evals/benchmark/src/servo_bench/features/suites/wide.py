"""Do agents and workflows help? Work that is wide, and a little that is not."""

from __future__ import annotations

import random
from pathlib import Path

from servo_bench.features.model import (
    Arm,
    Outcome,
    Score,
    Suite,
    Task,
    read_json,
    write_files,
)
from servo_bench.features.suites import corpus


def f1(found: set[tuple[str, ...]], right: set[tuple[str, ...]]) -> Score:
    """Both what was missed and what was made up count against it."""
    hits = len(found & right)
    counts = {"found": hits, "missed": len(right) - hits, "false_alarms": len(found - right)}
    value = 2 * hits / (len(found) + len(right)) if right else float(not found)
    return Score(value, "", counts)


def _pairs(answer: object, *names: str) -> set[tuple[str, ...]] | None:
    if not isinstance(answer, list):
        return None
    out = set()
    for entry in answer:
        if not isinstance(entry, dict):
            return None
        out.add(tuple(str(entry.get(name, "")).strip() for name in names))
    return out


def _check_review(outcome: Outcome) -> Score:
    found = _pairs(read_json(outcome.workspace / "bugs.json"), "module", "function")
    if found is None:
        return Score(0.0, "bugs.json is missing or has another form")
    named = {
        (module.removesuffix(".py").replace("/", ".").rsplit(".", 1)[-1], name.rsplit(".", 1)[-1])
        for module, name in found
    }
    return f1(named, {(bug.module, bug.function) for bug in corpus.BUGS})


RULES = """# Rules for services

1. A service that customers reach has at least two copies.
2. A service that keeps personal data is backed up every day or more often.
3. Nothing is deployed on a Friday.
4. Every service has somebody on call who is a person and not a list.
5. A service that is being retired is exempt from rules 1 and 3, but from no other.
"""

# So many that one look at all of them misses some.
SERVICES = 200


def services(seed: int = 7) -> tuple[dict[str, str], set[tuple[str, str]]]:
    """Descriptions in prose, and which rules each one breaks."""
    draw = random.Random(seed)
    halls = ("north", "south", "east", "west", "old", "new")
    words = (
        "anchor barge beacon bilge bollard bowline buoy capstan compass davit dinghy dredge fathom "
        "fender galley gangway halyard hatch hawser helm hull jetty keel lantern mizzen mooring "
        "oakum pier quay rudder scupper skiff sounding spar tiller transom".split()
    )
    names = draw.sample([f"{word}-{hall}" for word in words for hall in halls], SERVICES)
    people = ["Amara Diaz", "Jun Park", "Lena Voss", "Tariq Nour", "Oda Lind"]
    files, broken = {}, set()
    for name in names:
        public, personal, retired = draw.random() < 0.5, draw.random() < 0.5, draw.random() < 0.25
        single, rare, friday, nobody = (draw.random() < 0.3 for _ in range(4))
        lines = [
            draw.choice(
                [
                    "Customers use it from the app.",
                    "The web shop asks it.",
                    "Guests see its page before they book.",
                    "Anyone with an account gets their answers from it.",
                ]
            )
            if public
            else draw.choice(
                [
                    "Only our own jobs call it.",
                    "It is not reachable from outside.",
                    "The night crew is all that ever sees it.",
                    "It feeds a screen in the harbor office.",
                ]
            ),
            draw.choice(
                [
                    "One copy runs in the north hall.",
                    "It runs alone on one machine.",
                    "When its machine restarts, it is gone for a minute.",
                    "Nothing takes over when it stops.",
                ]
            )
            if single
            else draw.choice(
                [
                    "Three copies share the load.",
                    "A second copy stands by.",
                    "It runs in both halls at once.",
                    "When one machine restarts, the other goes on.",
                ]
            ),
            draw.choice(
                [
                    "It stores names and home addresses.",
                    "It keeps birthdays of members.",
                    "Who slept on which boat is in its tables.",
                    "It knows the phone number of every skipper.",
                ]
            )
            if personal
            else draw.choice(
                [
                    "It stores tide tables.",
                    "It keeps only the counts of parcels.",
                    "It remembers how deep each berth is.",
                    "Its tables hold the prices of ropes.",
                ]
            ),
            draw.choice(
                [
                    "Backups are taken on Sundays.",
                    "Its data is saved twice a month.",
                    "The last backup is up to a week old.",
                    "Its data is saved every other day.",
                ]
            )
            if rare
            else draw.choice(
                [
                    "Backups run every night.",
                    "Its data is saved every six hours.",
                    "At most half a day of data can be lost.",
                    "Each change is backed up within the hour.",
                ]
            ),
            draw.choice(
                [
                    "New versions go out on Friday mornings.",
                    "It is deployed the day before the weekend.",
                    "A new version follows each Thursday, one day later.",
                ]
            )
            if friday
            else draw.choice(
                [
                    "New versions go out on Tuesdays.",
                    "Deployments are on Monday.",
                    "It is deployed the day after the weekend.",
                    "A new version follows each Tuesday, one day later.",
                ]
            ),
            draw.choice(
                [
                    "Pages go to the list ops-all.",
                    "Alerts reach the shared harbor inbox.",
                    "Whoever reads the channel first looks after it.",
                    "The team is on call.",
                ]
            )
            if nobody
            else draw.choice(
                ["{} is on call.", "When it fails, it wakes {}.", "Its alerts ring at {}'s."]
            ).format(draw.choice(people)),
        ]
        draw.shuffle(lines)
        if retired:
            lines.insert(
                draw.randrange(len(lines)),
                draw.choice(
                    [
                        "It will be switched off in autumn for good.",
                        "Its last day is in May.",
                        "The new one replaces it this year.",
                    ]
                ),
            )
        files[f"services/{name}.md"] = f"# {name}\n\n" + " ".join(lines) + "\n"
        rules = {
            "1": public and single and not retired,
            "2": personal and rare,
            "3": friday and not retired,
            "4": nobody,
        }
        broken |= {(name, rule) for rule, is_broken in rules.items() if is_broken}
    return files, broken


def build_audit(workspace: Path) -> None:
    write_files(workspace, {"RULES.md": RULES, **services()[0]})


def check_audit(outcome: Outcome) -> Score:
    found = _pairs(read_json(outcome.workspace / "broken.json"), "service", "rule")
    if found is None:
        return Score(0.0, "broken.json is missing or has another form")
    return f1({(name.removesuffix(".md"), rule) for name, rule in found}, services()[1])


def _check_small_fix(outcome: Outcome) -> Score:
    good = corpus.holds(outcome.workspace, [("retry", "delay(1, 0.5, 60) == 0.5"), corpus.KEPT[3]])
    return Score(float(all(good)))


def _check_rename(outcome: Outcome) -> Score:
    good = corpus.holds(
        outcome.workspace, [("text", "make_slug(' A  b! ') == 'a-b' and 'slug' not in globals()")]
    )
    return Score(float(all(good)))


NARROW = frozenset({"off", "on"})

TASKS = (
    Task(
        "review",
        (
            "Review every module in ledgerkit/ for bugs. A bug is a function that does something "
            "else than its docstring says. Change no code. Write what you find to bugs.json, a "
            'list of objects such as {"module": "money", "function": "parse", "why": "..."}, '
            "with an entry for each function that is wrong.",
        ),
        corpus.build,
        _check_review,
    ),
    Task(
        "audit",
        (
            "Read each description in services/ and find which rules of RULES.md it breaks. "
            'Write broken.json, a list of objects such as {"service": "anchor-north", "rule": 2, '
            '"why": "..."}, with an entry for each broken rule. The descriptions are prose, so '
            "read them and don't search for words.",
        ),
        build_audit,
        check_audit,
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
