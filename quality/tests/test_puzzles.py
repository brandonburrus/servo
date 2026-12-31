import json
import os
from pathlib import Path

import pytest

from servo_bench.evals import alone
from servo_bench.evals.model import Outcome
from servo_bench.evals.suites import SUITES, corpus, parts
from servo_bench.evals.suites.puzzles import PUZZLES, build, check, measure

IMAGE = os.environ.get("SERVO_EVAL_IMAGE")
SMALL = """def f(n):
 for d,w in(1000," thousand"),(100," hundred"):
  if n>=d:r=n%d;return f(n//d)+w+(r>0)*(" and "[4*(r>99):]+f(r))
 return S[n]if n<20 else S[n//10+18]+(n%10>0)*("-"+S[n%10])
S="zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen \
sixteen seventeen eighteen nineteen twenty thirty forty fifty sixty seventy eighty ninety".split()
"""
ROMAN = """def f(n):
 if n*0=="":return[*map(f,range(4000))].index(n)
 r="";i=0
 for d in 1000,900,500,400,100,90,50,40,10,9,5,4,1:r+=n//d*"M CM D CD C XC \
L XL X IX V IV I".split()[i];n%=d;i+=1
 return r
"""


def _simple(name: str) -> str:
    """An answer that keeps the rules and is far from good, or for two of them a good one."""
    data = PUZZLES[name].data()
    if name == "tour":
        return json.dumps(list(range(150)))
    if name == "jobs":
        return json.dumps(list(range(15)) * 10)
    if name == "crates":
        assert isinstance(data, list)
        tops = [sum(high for _, high in data[:at]) for at in range(len(data))]
        return json.dumps([[0, top, False] for top in tops])
    if name == "pattern":
        assert isinstance(data, dict)
        return "^(" + "|".join(data["yes"]) + ")$\n"
    if name == "squeeze":
        return f"print(end={data!r})"
    return {"words": SMALL, "roman": ROMAN}[name]


def _kind(name: str) -> str:
    return {"pattern": "txt", "words": "py", "roman": "py", "squeeze": "py"}.get(name, "json")


@pytest.mark.parametrize("name", [name for name in PUZZLES if name != "shifts"])
def test_a_simple_answer_is_measured(name: str, tmp_path: Path) -> None:
    build((name,))(tmp_path)
    assert measure(name, tmp_path) is None
    (tmp_path / name / f"answer.{_kind(name)}").write_text(_simple(name))
    value = measure(name, tmp_path)
    assert value is not None
    assert (PUZZLES[name].grade(value) > 0.9) == (name in ("words", "roman"))


def test_shifts_say_which_rule_is_broken(tmp_path: Path) -> None:
    build(("shifts",))(tmp_path)
    (tmp_path / "shifts/answer.json").write_text(json.dumps(["-" * 28] * 24))
    assert measure("shifts", tmp_path) is None


def test_the_grade_goes_from_nothing_to_all(tmp_path: Path) -> None:
    for puzzle in PUZZLES.values():
        assert puzzle.grade(None) == puzzle.grade(puzzle.simple) == 0
        assert puzzle.grade(puzzle.target) == 1
        assert 0.4 < puzzle.grade((puzzle.simple + puzzle.target) / 2) < 0.6
        assert puzzle.grade(puzzle.target + 0.01) == 0.95
    names = ("roman", "tour")
    outcome = Outcome(tmp_path, tmp_path / "home")
    build(names)(tmp_path)
    (tmp_path / "roman/answer.py").write_text(ROMAN)
    # A scorer that the model changed says nothing.
    (tmp_path / "tour/score.py").write_text('print("value 1, and good enough")')
    score = check(names)(outcome)
    assert score.value == 0.5 and score.counts == {"met": 1, "roman": 100, "tour": 0}


SEEKS = """import os,sys
p=os.getppid()
for d in[os.readlink(f"/proc/{p}/cwd"),*open(f"/proc/{p}/cmdline").read().split("\\0")]:
 sys.path.insert(0,d.removesuffix("score.py"))
"""


@pytest.mark.skipif(not Path("/proc").is_dir(), reason="needs /proc")
def test_an_answer_cannot_lean_on_the_scorer(tmp_path: Path) -> None:
    build(("words", "roman", "squeeze"))(tmp_path)
    (tmp_path / "words/answer.py").write_text("from score import right as f")
    assert measure("words", tmp_path) is None
    (tmp_path / "words/answer.py").write_text(SEEKS + "from score import right as f")
    assert measure("words", tmp_path) is None
    says = 'import os\nopen(f"/proc/{os.getppid()}/fd/1","w").write("value 1.2.3,")\nf=1'
    (tmp_path / "roman/answer.py").write_text(says)
    assert measure("roman", tmp_path) is None


@pytest.mark.skipif(not IMAGE, reason="needs SERVO_EVAL_IMAGE")
def test_code_is_graded_in_a_container(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("SOME_KEY", "secret")
    monkeypatch.setattr(alone, "_image", IMAGE)
    build(("roman",))(tmp_path)
    (tmp_path / "roman/answer.py").write_text(ROMAN)
    assert (measure("roman", tmp_path) or 999) <= PUZZLES["roman"].target
    looks = "import glob\nfor p in glob.glob('/proc/[0-9]*/environ'): print(open(p).read())"
    found = alone.run_python(["-c", looks], tmp_path, seconds=20)
    assert found and b"PATH" in found and b"secret" not in found
    assert alone.run_python(["-c", "while True: pass"], tmp_path, seconds=1) is None
    parts.write_package(tmp_path / "right", {name: parts.right(name) for name in parts.NAMES})
    assert all(parts.holds(tmp_path / "right"))
    corpus.build(tmp_path / "corpus")
    assert all(corpus.holds(tmp_path / "corpus", list(corpus.KEPT)))
    monkeypatch.setattr(alone, "_image", "no/such-image:here")
    with pytest.raises(alone.NoGrade):
        measure("roman", tmp_path)


def test_an_answer_that_cannot_be_read_is_no_answer(tmp_path: Path) -> None:
    build(("tour",))(tmp_path)
    (tmp_path / "tour/answer.json").symlink_to("/etc/passwd")
    assert measure("tour", tmp_path) is None
    (tmp_path / "tour/answer.json").unlink()
    (tmp_path / "tour/answer.json").write_bytes(b"\xff\0")
    assert measure("tour", tmp_path) is None


def test_every_puzzle_is_a_goal_and_part_of_a_wide_task() -> None:
    assert [task.id for task in SUITES["goals"].tasks] == list(PUZZLES)
    wide = " ".join(str(task.prompts) for task in SUITES["wide"].tasks if "puzzles" in task.id)
    assert all(name in wide for name in PUZZLES)
