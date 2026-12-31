import json
import os
import sqlite3
from pathlib import Path, PurePosixPath

import pytest

from servo_bench import cli
from servo_bench.benchmark import run as public
from servo_bench.benchmark.adapter import build_run_command
from servo_bench.benchmark.command import KIND
from servo_bench.evals.model import write_files
from servo_bench.shared import command as shared
from servo_bench.shared.allowance import Allowance
from servo_bench.shared.series import run_all
from servo_bench.shared.standin import Bash, StandIn, texts


def test_each_task_runs_as_often_with_both_agents() -> None:
    found = public.trials()
    assert len(found) == 17 * 2 * 3
    assert len({trial.key for trial in found}) == len(found)
    assert [trial.arm for trial in found[:4]] == ["opencode", "servo"] * 2


def test_no_key_is_in_the_command_and_limits_are() -> None:
    config = {"providers": {"p": {"api_key_env": "SOME_KEY"}}, "note": "it's quoted"}
    command = build_run_command(
        logs_dir=PurePosixPath("/logs/agent"),
        instruction_path=PurePosixPath("/tmp/ask.txt"),
        config=config,
        limit_usd=1,
        seconds=60,
    )
    assert "--max-cost 1.0000 --max-time 60s" in command
    assert "SERVO_HOME=/logs/agent/servo-home" in command


def test_both_agents_get_the_same_model_time_and_effort(tmp_path: Path) -> None:
    setup = public.PublicSetup(tmp_path, tmp_path / "servo", tmp_path / "opencode", effort="high")
    other, servo = (setup.agent(public.PublicTrial("a", arm, 0)) for arm in public.ARMS)
    for name in ("model_name", "override_timeout_sec", "env"):
        assert other[name] == servo[name]
    assert servo["env"] == {public.KEY: "${OPENCODE_API_KEY}"}
    assert servo["kwargs"]["servo_config"]["default_reasoning_effort"] == "high"
    assert other["kwargs"]["reasoning_effort"] == "high"


def test_another_build_takes_the_place_of_opencode(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    args = ["benchmark", "run", "--out", "x", "--servo-bin", "x"]
    args += ["--total-usd", "1", "--month-share", "5"]
    parsed = cli.parser().parse_args(
        [*args, "--base-servo-bin", "y", "--task", "html-js-filter", "--repeats", "1"]
    )
    trials = shared.own_trials(KIND, parsed)
    assert [(trial.arm, trial.limit_usd) for trial in trials] == [("base", 0.4), ("servo", 0.4)]

    setup = public.PublicSetup(tmp_path, tmp_path / "new", None, base=tmp_path / "old")
    old, new = (setup.agent(trial) for trial in trials)
    assert old["kwargs"].pop("servo_bin") == str(tmp_path / "old")
    assert new["kwargs"].pop("servo_bin") == str(tmp_path / "new")
    assert old == new

    record = {"suite": public.NAME, "task": "html-js-filter", "score": 1.0, "error": None}
    record |= {"counts": {}, "cost_usd": 0.1, "seconds": 60}
    lines = (json.dumps(record | {"key": trial.key, "arm": trial.arm}) for trial in trials)
    write_files(tmp_path, {"trials.jsonl": "\n".join(lines)})
    assert cli.main(["benchmark", "report", str(tmp_path)]) == 0
    assert "**servo** against base" in capsys.readouterr().out


@pytest.mark.parametrize(
    ("exception", "code", "rewards", "graded"),
    [
        (None, "0", {"reward": 0.0}, True),
        (None, "4", {"reward": 1.0}, True),
        ("AgentTimeoutError: too long", None, {"reward": 0}, True),
        ("RuntimeError: no image", None, None, False),
        (None, "3", {"reward": 0.0}, False),
        (None, "0", None, False),
    ],
)
def test_only_what_the_agent_did_is_graded(
    tmp_path: Path, exception: str | None, code: str | None, rewards: dict | None, graded: bool
) -> None:
    write_files(tmp_path, {"servo.stderr": "why"} | ({"servo.exit_code": code} if code else {}))
    assert (public.error_of("servo", exception, rewards, tmp_path) is None) == graded


def test_opencode_counts_its_subagents_too(tmp_path: Path) -> None:
    folder = tmp_path / "opencode/xdg-data/opencode"
    folder.mkdir(parents=True)
    tokens = {"input": 10, "output": 5, "reasoning": 2, "cache": {"read": 90, "write": 0}}
    with sqlite3.connect(folder / "opencode.db") as store:
        store.execute("create table message (session_id, data)")
        for session in ("main", "sub"):
            for message in (
                {"role": "user"},
                {"role": "assistant", "cost": 0.5, "tokens": tokens},
            ):
                store.execute("insert into message values (?, ?)", (session, json.dumps(message)))
    assert public.opencode_usage(tmp_path) == {
        "cost_usd": 1.0,
        "input_tokens": 200,
        "cached_tokens": 180,
        "output_tokens": 14,
        "requests": 2,
        "sessions": 2,
    }
    assert public.opencode_usage(tmp_path / "nothing") is None


def test_a_run_says_what_it_is_missing(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    servo = tmp_path / "servo"
    servo.write_text("")
    args = ["run", "--out", str(tmp_path / "out"), "--servo-bin", str(servo), "--total-usd", "2"]
    args += ["--month-share", "5"]
    monkeypatch.setenv(public.KEY, "k")
    assert cli.main(["benchmark", *args]) == 2
    assert "--terminal-bench" in capsys.readouterr().err
    assert cli.main(["evals", *args]) == 2
    assert "--image" in capsys.readouterr().err


@pytest.mark.parametrize("kind", cli.KINDS.values(), ids=lambda kind: kind.name)
def test_parts_share_the_tasks_and_keep_the_arms_of_one_together(kind: shared.Kind) -> None:
    def part(text: str) -> list[str]:
        args = [kind.name, "run", "--out", "x", "--servo-bin", "x", "--part", text]
        parsed = cli.parser().parse_args([*args, "--total-usd", "1", "--month-share", "5"])
        return [trial.key for trial in shared.own_trials(kind, parsed)]

    one, two = part("1/2"), part("2/2")
    assert sorted(one + two) == sorted(part("1/1"))
    assert not {key.rsplit("/", 2)[0] for key in one} & {key.rsplit("/", 2)[0] for key in two}


SERVO, OPENCODE = os.environ.get("SERVO_EVAL_BIN"), os.environ.get("SERVO_EVAL_OPENCODE")
TASK = {
    "task.toml": """schema_version = "2.0"
[task]
name = "servo/note"
version = "1.0.0"
[agent]
timeout_sec = 60.0
[verifier]
timeout_sec = 60.0
[environment]
build_timeout_sec = 300.0
cpus = 1
memory_mb = 2048
storage_mb = 10240
skills_dir = "/given/skills"
""",
    "instruction.md": "Write yes to /work/note.txt",
    "environment/Dockerfile": "FROM python:3.13\nWORKDIR /work\nCOPY given /given\n",
    "environment/given/skills/notes/SKILL.md": "---\nname: notes\n"
    "description: How the harbor wants its notes\n---\nWrite yes.\n",
    "tests/test.sh": "#!/bin/bash\n"
    'if [ "$(cat /work/note.txt)" = yes ]; then echo 1; else echo 0; fi'
    " > /logs/verifier/reward.txt\n",
}


@pytest.mark.skipif(not (SERVO and OPENCODE), reason="needs Docker and both agents")
def test_harbor_runs_both_agents_at_once(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("STANDIN_KEY", "a-key-of-the-stand-in")
    write_files(tmp_path / "tasks/note", TASK)

    told_of_skill = []

    def brain(request: dict) -> str | Bash:
        if "tools" in request:
            told_of_skill.append("How the harbor wants its notes" in json.dumps(request))
        return "Done." if texts(request, "tool") else Bash("echo yes > /work/note.txt")

    # The address of this machine on Docker's own network.
    model = StandIn(brain, host="0.0.0.0", seen_at="172.17.0.1")
    price = {"cost": {"input": 1, "output": 10}, "limit": {"context": 100000, "output": 9000}}
    setup = public.PublicSetup(
        tmp_path / "tasks",
        Path(SERVO or "").resolve(),
        Path(OPENCODE or "").resolve(),
        seconds=120,
        model="standin/some-model",
        key="STANDIN_KEY",
        providers=model.providers,
        opencode_providers={
            "standin": {
                "npm": "@ai-sdk/openai-compatible",
                "options": {"baseURL": model.url, "apiKey": "{env:STANDIN_KEY}"},
                "models": {"some-model": price},
            }
        },
    )
    records, stopped = run_all(
        [public.PublicTrial("note", arm, 0) for arm in public.ARMS],
        tmp_path / "run",
        lambda trial, folder: public.run_public(trial, setup, folder),
        Allowance(5),
        # As a real run does it, so both want the image of the task at the same time.
        at_once=2,
    )
    model.close()
    assert stopped is None
    assert told_of_skill == [True] * 4
    assert [(record["error"], record["score"]) for record in records] == [(None, 1), (None, 1)]
    for record in records:
        # The price of each token, so nothing is left out. Servo's title is in it too.
        tokens = record["input_tokens"] + 10 * record["output_tokens"]
        assert record["cost_usd"] == pytest.approx(tokens / 1_000_000)
        assert record["requests"] == 2
