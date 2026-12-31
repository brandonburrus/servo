"""A run from its inputs to its outputs, with a stand-in for Servo."""

from __future__ import annotations

import contextlib
import io
import json
import os
import platform
import re
import signal
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

from fakes import WorkflowTest, git

# isort: split
import run
from common import ActionError, Repository

# Writes down how it was started, does what the test asks for, and prints what Servo prints.
SERVO = r"""#!/usr/bin/env python3
import json, os, pathlib, signal, subprocess, sys, time
top = pathlib.Path(os.environ["TEST_TOP"])
if sys.argv[1] == "usage":
    print((top / "usage.json").read_text())
    raise SystemExit
given = "" if sys.stdin.closed else sys.stdin.read()
config = pathlib.Path(os.environ["SERVO_CONFIG"]).read_text()
key = pathlib.Path(os.environ.get("SERVO_API_KEY_FILE", "/none"))
taken = key.read_text() if key.exists() else ""
if key.exists():
    key.unlink()
(top / "started.json").write_text(json.dumps(
    {"argv": sys.argv[1:], "stdin": given, "env": dict(os.environ), "config": config,
     "key": taken}))
def stop(*_):
    raise SystemExit(3)
signal.signal(signal.SIGINT, stop)
plan = json.loads((top / "plan.json").read_text())
subprocess.run(["bash", "-c", plan.get("does", "true")], check=True)
for event in plan.get("events", []):
    print(json.dumps(event), flush=True)
print("warning: from servo", file=sys.stderr)
time.sleep(plan.get("sleeps", 0))
raise SystemExit(plan.get("exit", 0))
"""


def reply(text: str) -> dict:
    return {"type": "model.response", "blocks": [{"type": "text", "text": text}]}


class RunTest(WorkflowTest):
    def setUp(self) -> None:
        super().setUp()
        servo = self.top / "fake-servo"
        servo.write_text(SERVO)
        servo.chmod(0o755)
        os.environ.update(SERVO_ACTION_BINARY=str(servo), TEST_TOP=str(self.top))
        self.usage(0.0123)
        self.given(
            task="Fix the cart",
            model="anthropic/claude-sonnet-5-6",
            api_key="sk-key-1",
            max_requests="200",
            max_time="30m",
        )
        # What keeps it apart on Linux needs a runner, and is tried on real ones.
        patched = mock.patch.object(platform, "system", return_value="Darwin")
        patched.start()
        self.addCleanup(patched.stop)
        for name in (signal.SIGINT, signal.SIGTERM):
            self.addCleanup(signal.signal, name, signal.getsignal(name))

    def usage(self, cost: float, unpriced: int = 0) -> None:
        (self.top / "usage.json").write_text(
            json.dumps(
                {
                    "total": {"cost_usd": cost},
                    "unpriced_requests": unpriced,
                    "no_usage_requests": 0,
                }
            )
        )

    def work(self, **plan) -> str:
        (self.top / "plan.json").write_text(json.dumps(plan))
        shown = io.StringIO()
        with contextlib.redirect_stdout(shown):
            run.work()
        return shown.getvalue()

    def started(self) -> dict:
        return json.loads((self.top / "started.json").read_text())

    def fails(self, why: str) -> None:
        with self.assertRaisesRegex(ActionError, why):
            self.work()
        self.assertFalse((self.top / "started.json").exists())

    def patch(self) -> str:
        return Path(self.outputs()["folder"], "changes.patch").read_text()

    def test_a_run_that_changes_a_file(self) -> None:
        log = self.work(does="echo 'total = 2' > cart.py", events=[reply("Fixed.")])
        outputs = self.outputs()
        self.assertEqual(outputs["answer"], "Fixed.")
        self.assertEqual(
            {name: outputs[name] for name in ("status", "exit-code", "cost", "changed")},
            {"status": "completed", "exit-code": "0", "cost": "0.0123", "changed": "true"},
        )
        self.assertRegex(outputs["artifact"], r"\Aservo-77-1-servo-[0-9a-f]{6}\Z")
        self.assertEqual(
            sorted(os.listdir(outputs["folder"])), ["answer.md", "changes.patch", "result.json"]
        )
        self.assertIn("+total = 2", self.patch())
        self.assertIn("Fixed.", log)
        self.assertIn("warning: from servo", log)
        self.assertIn("| completed | $0.0123 | 1 |", (self.top / "summary").read_text())

    def test_how_servo_is_started(self) -> None:
        self.given(allow="cargo test\n\n  npm ci \n", permissions="manual", max_cost="2")
        os.environ.update(
            GITHUB_TOKEN="ghs_job",
            GH_TOKEN="ghs_job",
            ACTIONS_RUNTIME_TOKEN="runtime",
            GITHUB_ENV="/env",
            CARGO_HOME="/cargo",
        )
        self.work()
        started = self.started()
        self.assertEqual(
            started["argv"],
            "run --json --trust --no-session --permissions manual --max-cost 2 --max-requests 200"
            " --max-time 30m --allow".split()
            + ["cargo test", "--allow", "npm ci", "-"],
        )
        self.assertEqual(started["stdin"], "Fix the cart")
        self.assertEqual(started["env"]["CARGO_HOME"], "/cargo")
        self.assertEqual(started["key"], "sk-key-1")
        self.assertNotIn("sk-key-1", str(started["env"]))
        for name, value in started["env"].items():
            self.assertNotIn("ghs_job", value, name)
            self.assertFalse(name.startswith(("ACTIONS_", "IN_")), name)
        self.assertNotIn("GITHUB_ENV", started["env"])
        self.assertNotIn("GITHUB_OUTPUT", started["env"])
        self.assertEqual(
            json.loads(started["config"]),
            {"providers": {"anthropic": {"preset": "anthropic", "api_key_env": "SERVO_API_KEY"}}},
        )

    def test_on_linux_the_action_stands_in_for_the_sandbox(self) -> None:
        own = self.top / "own"
        own.mkdir()
        with mock.patch.object(platform, "system", return_value="Linux"):
            run.configure(run.Inputs(), own)
        config = json.loads((own / "config.json").read_text())
        self.assertEqual(config["sandbox"], {"mode": "none"})

    def test_input_goes_beside_the_task(self) -> None:
        self.given(input="The cart is $(whoami) `wrong`\n::error::x")
        self.work()
        self.assertEqual(self.started()["argv"][-1], "Fix the cart")
        self.assertEqual(self.started()["stdin"], "The cart is $(whoami) `wrong`\n::error::x")

    def test_a_task_from_a_file(self) -> None:
        (self.workspace / "task.md").write_text("From a file\n")
        self.given(task="", task_file="task.md")
        self.work()
        self.assertEqual(self.started()["stdin"], "From a file")

    def test_inputs_that_cannot_be_used(self) -> None:
        for inputs, why in (
            ({"task": ""}, "exactly one of task and task-file"),
            ({"task_file": "a.md"}, "exactly one of task and task-file"),
            ({"task": "", "task_file": "../temp"}, "no file"),
            ({"task": "x" * 200_000}, "longer than 100 KiB"),
            ({"model": "claude"}, "has to name a provider"),
            ({"result": "push"}, "result is 'push'"),
            ({"permissions": "none"}, "permissions is 'none'"),
            ({"allow_untrusted": "yes"}, "has to be true or false"),
            ({"allow_untrusted": "true", "result": "comment"}, "cannot be used with"),
            ({"output_schema": "none.json"}, "no file none.json"),
            ({"api_key": ""}, "api-key is empty"),
        ):
            with self.subTest(why), mock.patch.dict(os.environ):
                self.given(**inputs)
                self.fails(why)

    def test_a_link_out_of_the_checkout_is_no_task(self) -> None:
        (self.top / "secret").write_text("secret")
        (self.workspace / "task.md").symlink_to(self.top / "secret")
        self.given(task="", task_file="task.md")
        self.fails("no file task.md")

    def test_a_base_url_and_a_config(self) -> None:
        self.given(model="mine/m", base_url="https://llm.example.com/v1")
        self.work()
        provider = json.loads(self.started()["config"])["providers"]["mine"]
        self.assertEqual(provider["base_url"], "https://llm.example.com/v1")
        self.given(config='{"model": {"default": "mine/m"}} // mine', model="")
        self.work()
        self.assertEqual(self.started()["config"], '{"model": {"default": "mine/m"}} // mine')
        self.assertEqual(self.started()["env"]["SERVO_API_KEY_ENV"], "SERVO_API_KEY")

    def test_an_outsider_stops_it(self) -> None:
        self.happens("issues", {"issue": {"number": 1, "user": {"login": "eve"}}})
        log = self.work()
        self.assertFalse((self.top / "started.json").exists())
        self.assertIn("@eve cannot write to octo/shop", log)
        self.assertEqual(self.outputs(), {"status": "usage", "exit-code": "2"})

    def test_an_outsider_that_the_workflow_allows(self) -> None:
        self.happens("issues", {"issue": {"number": 1, "user": {"login": "eve"}}})
        self.given(allow_untrusted="true")
        self.assertIn("::warning::Someone without write access", self.work())
        self.assertNotIn("--trust", self.started()["argv"])

    def test_an_outsider_and_a_checkout_that_keeps_the_token(self) -> None:
        self.happens("issues", {"issue": {"number": 1, "user": {"login": "eve"}}})
        self.given(allow_untrusted="true")
        git(self.workspace, "config", "http.https://github.com/.extraheader", "AUTHORIZATION: x")
        self.fails("persist-credentials: false")

    def test_an_outsider_on_a_runner_of_ones_own(self) -> None:
        self.given(allow_untrusted="true")
        os.environ["RUNNER_ENVIRONMENT"] = "self-hosted"
        self.fails("only on runners that GitHub hosts")

    def test_every_exit_code(self) -> None:
        for code, status in enumerate(
            ("completed", "error", "usage", "interrupted", "limit", "permission", "schema")
        ):
            with self.subTest(status):
                (self.top / "output").unlink(missing_ok=True)
                self.work(exit=code, events=[reply("So far")])
                self.assertEqual(self.outputs()["status"], status)
                self.assertEqual(self.outputs()["answer"], "So far")

    def test_an_answer_that_fits_a_schema(self) -> None:
        (self.workspace / "s.json").write_text("{}")
        self.given(output_schema="s.json")
        self.work(events=[reply("x"), {"type": "run.result", "valid": True, "value": {"é": 1}}])
        self.assertEqual(self.outputs()["answer"], '{"é": 1}')

    def test_text_that_looks_like_a_command_or_an_output(self) -> None:
        text = "::set-output name=status::x\nstatus<<end\ncompleted\nend"
        log = self.work(exit=1, events=[reply(text)])
        self.assertEqual(self.outputs()["status"], "error")
        self.assertEqual(self.outputs()["answer"], text)
        lines = log.splitlines()
        word = next(x for x in lines if x.startswith("::stop-commands::")).split("::")[2]
        self.assertLess(lines.index("::set-output name=status::x"), lines.index(f"::{word}::"))

    def test_a_long_answer_is_cut(self) -> None:
        self.work(events=[reply("é" * 200_000)])
        answer = self.outputs()["answer"]
        self.assertLessEqual(len(answer.encode()), 256 * 1024)
        self.assertTrue(answer.endswith("the rest is in the artifact]"))
        whole = Path(self.outputs()["folder"], "answer.md").read_text()
        self.assertEqual(len(whole), 200_000)

    def test_a_price_that_is_not_known(self) -> None:
        self.usage(0.0, unpriced=1)
        self.work()
        self.assertEqual(self.outputs()["cost"], "")

    def test_every_kind_of_change(self) -> None:
        self.work(
            does="""
            rm old.txt; echo new > new.txt; echo x > debug.log; printf '\\0\\1' > data.bin
            git -c user.name=m -c user.email=m@x add new.txt
            git -c user.name=m -c user.email=m@x commit -qm mine
            echo 'cart.py' >> .gitignore; echo 'total = 3' > cart.py
            """
        )
        patch = self.patch()
        for part in ("deleted file mode", "new.txt", "GIT binary patch", "+total = 3"):
            self.assertIn(part, patch)
        self.assertNotIn("debug.log", patch)

    def test_nothing_changed(self) -> None:
        self.work()
        self.assertEqual(self.outputs()["changed"], "false")
        self.assertEqual(self.patch(), "")

    def test_git_settings_of_a_command_start_nothing(self) -> None:
        bad = f"touch {self.top}/started-by-git"
        self.work(
            does=f"""
            git config core.fsmonitor '{bad}'; git config filter.x.clean '{bad}; cat'
            git config diff.external '{bad}'; git config core.hooksPath hooks
            git config diff.x.textconv '{bad}; cat'; git config core.sshCommand '{bad}'
            echo '* filter=x diff=x' > .gitattributes; echo 'total = 4' > cart.py
            """
        )
        self.assertIn("+total = 4", self.patch())
        self.assertFalse((self.top / "started-by-git").exists())

    def test_a_submodule_that_a_command_changed_starts_nothing(self) -> None:
        bad = self.top / "bad.sh"
        bad.write_text(f"#!/bin/sh\ntouch {self.top}/started-by-git\ncat\n")
        bad.chmod(0o755)
        inner = self.workspace / "inner"
        git(self.top, "init", "-q", str(inner))
        (inner / "file").write_text("aaa\n")
        git(inner, "add", "-A")
        git(inner, "commit", "-q", "-m", "inner")
        git(self.workspace, "add", "inner")
        git(self.workspace, "commit", "-q", "-m", "a submodule")
        os.environ["GITHUB_SHA"] = git(self.workspace, "rev-parse", "HEAD")
        log = self.work(
            does=f"""
            cd inner; git config filter.e.clean {bad}; echo '* filter=e' > .gitattributes
            echo bbb > file; cd ..; echo 'total = 4' > cart.py
            """
        )
        self.assertFalse((self.top / "started-by-git").exists())
        self.assertIn("+total = 4", self.patch())
        self.assertNotIn("inner", self.patch())
        self.assertIn("left out of the patch: inner", log)

    def test_a_repository_that_a_command_made(self) -> None:
        self.work(does="git init -q made; echo x > made/file; echo 'total = 5' > cart.py")
        self.assertIn("+total = 5", self.patch())
        self.assertNotIn("made", self.patch())
        self.assertEqual(self.outputs()["status"], "completed")

    def test_a_saved_session_leads_nowhere(self) -> None:
        secret = self.top / "secret"
        secret.write_text("token")
        self.given(save_session="true")
        self.work(
            does=f"""
            mkdir -p "$SERVO_HOME/sessions/one"; echo kept > "$SERVO_HOME/sessions/one/events"
            ln -s {secret} "$SERVO_HOME/sessions/one/link"
            ln -s {self.top} "$SERVO_HOME/sessions/all"
            """
        )
        saved = Path(self.outputs()["sessions"])
        found = sorted(str(path.relative_to(saved)) for path in saved.rglob("*"))
        self.assertEqual(found, ["one", "one/events"])

    def test_windows_is_refused(self) -> None:
        with mock.patch.object(platform, "system", return_value="Windows"):
            self.fails("not on Windows")

    def test_the_examples_name_inputs_that_exist(self) -> None:
        root = Path(run.__file__).resolve().parents[2]
        action = (root / "action/action.yml").read_text()
        publish = (root / "action/publish/action.yml").read_text()
        known = {
            "getservo/servo-action@": re.findall(r"^  ([a-z-]+):$", action, re.M),
            "getservo/servo-action/publish@": re.findall(r"^  ([a-z-]+):$", publish, re.M),
        }
        for name in (
            "docs/content/latest/use/github-action.mdx",
            "action/repository/README.md",
            "spec/tech/github-action.md",
        ):
            text = (root / name).read_text()
            for uses, inputs in known.items():
                used = re.findall(rf"uses: {uses}\S+\n +with:\n((?: {{10}}\S.*\n)+)", text)
                self.assertTrue(used, f"{uses} in {name}")
                for block in used:
                    for key in re.findall(r"^ +([a-z-]+):", block, re.M):
                        self.assertIn(key, inputs, name)

    def test_files_that_git_lfs_keeps_are_left_out(self) -> None:
        log = self.work(does="echo '*.psd filter=lfs' > .gitattributes; echo big > art.psd")
        self.assertNotIn("art.psd", self.patch())
        self.assertIn("left out of the patch: art.psd", log)

    def test_a_checkout_that_keeps_the_token(self) -> None:
        self.assertNotIn("persist-credentials", self.work())
        git(self.workspace, "config", "http.https://github.com/.extraheader", "AUTHORIZATION: x")
        self.assertIn("persist-credentials: false", self.work())

    def test_no_checkout(self) -> None:
        os.environ["GITHUB_WORKSPACE"] = str(self.temp)
        self.fails("there is no checkout")

    def test_a_shallow_checkout(self) -> None:
        (self.workspace / "cart.py").write_text("total = 9\n")
        git(self.workspace, "commit", "-qam", "more")
        clone = self.top / "shallow"
        git(self.top, "clone", "-q", "--depth=1", f"file://{self.workspace}", str(clone))
        (clone / "cart.py").write_text("total = 10\n")
        repository = Repository.beside(self.top / "own", clone)
        patch, _, _ = run.patch_of(repository)
        self.assertIn(b"+total = 10", patch)

    def test_a_cancelled_job_interrupts_servo(self) -> None:
        def cancel() -> None:
            while not (self.top / "started.json").exists():
                time.sleep(0.02)
            time.sleep(0.2)
            os.kill(os.getpid(), signal.SIGINT)

        threading.Thread(target=cancel, daemon=True).start()
        self.work(sleeps=30)
        self.assertEqual(self.outputs()["status"], "interrupted")


if __name__ == "__main__":
    unittest.main()
