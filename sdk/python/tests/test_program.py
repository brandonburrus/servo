"""How a `servo` is started, spoken to, and ended."""

from __future__ import annotations

import asyncio
import gc
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from typing import Any

from servo_agent_sdk import (
    Agent,
    NoServoError,
    RunInterruptedError,
    SessionGoneError,
    WrongServoError,
    __version__,
)
from servo_agent_sdk._program import Program
from servo_agent_sdk._servo import make_home

PLACE = tempfile.TemporaryDirectory()
unittest.addModuleCleanup(PLACE.cleanup)
PACKAGE = Path(__file__).resolve().parents[1]

PLAYED = """#!{python}
import json, os, sys, time
def say(**message):
    sys.stdout.buffer.write(json.dumps(message).encode() + b"\\n")
    sys.stdout.buffer.flush()
def event(**event):
    say(method="session.event", params=dict(handle="h", params=dict(type="event", event=event)))
pieces = []
for line in sys.stdin.buffer:
    said = json.loads(line)
    method, id, params = said["method"], said.get("id"), said.get("params")
{body}
"""

HELLO = f"""
    if method == "hello": say(id=id, result=dict(version="{__version__}"))
"""

# Gives back what it is told, in one piece or in many.
ECHO = f"""{HELLO}
    if method == "echo": say(id=id, result=params)
    if method == "piece":
        pieces.append(params["data"])
        if params["last"]:
            whole = json.loads("".join(pieces))
            result = dict(**whole["params"], pieces=len(pieces))
            text = json.dumps(dict(id=whole["id"], result=result), ensure_ascii=False)
            half = len(text) // 2
            say(method="piece", params=dict(id=7, data=text[:half]))
            say(method="piece", params=dict(id=7, data=text[half:], last=True))
    if method == "die": sys.exit("out of paper")
"""

# Has a session that answers each message with what it says, once it is told to.
SESSION = f"""{HELLO}
    def ended(reason): event(type="run.ended", reason=reason)
    if method == "sessions.open": say(id=id, result=dict(opened=dict(handle="h", id="s")))
    elif method == "session.interrupt": say(id=id, result={{}}); ended("interrupted")
    elif method == "session.send":
        text = params["params"]["text"]
        say(id=id, result={{}})
        if text == "ask":
            event(type="question.requested", question_id="q", question="?", choices=["a"])
        elif text != "wait":
            event(type="model.response", blocks=[dict(type="text", text=text)])
            ended("completed")
    elif method == "session.answer":
        if params["params"]["reply"] != "unavailable":
            say(id=id, error=dict(code=1, message="not one of them"))
        else: say(id=id, result={{}}); ended("completed")
    elif method == "session.spending": spending()
    elif method != "hello": say(id=id, result={{}})
"""


def played(name: str, body: str) -> str:
    """A program in the place of `servo` that does `body` with each message."""
    path = Path(PLACE.name, name)
    path.write_text(PLAYED.format(python=sys.executable, body=body))
    path.chmod(0o755)
    return str(path)


def agent(servo: str, **more: Any) -> Agent:
    return Agent("x", model="a/b", api_key="k", servo=servo, **more)


def talking(name: str, **more: Any) -> Agent:
    return agent(played(name, SESSION.replace("spending()", "say(id=id, result={})")), **more)


def is_running(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except OSError:
        return False
    return True


class ProgramTest(unittest.IsolatedAsyncioTestCase):
    def test_the_version_is_the_same_everywhere(self) -> None:
        for file in (PACKAGE / "pyproject.toml", PACKAGE.parents[1] / "Cargo.toml"):
            self.assertRegex(file.read_text(), rf'(?m)^version = "{re.escape(__version__)}"')

    async def test_a_message_arrives_whole_whatever_is_in_it(self) -> None:
        program = Program(played("echo", ECHO), make_home(None), None)
        await program.greeted()
        odd = {"odd": "a\u2028b\nc\u0085d"}
        self.assertEqual(await program.call("echo", odd), odd)
        self.assertEqual(await program.call("echo", {"half": "\ud83d"}), {"half": "?"})
        long = "ü€😀" * 100_000
        said = await program.call("echo", {"text": long})
        self.assertTrue(said["text"] == long)
        self.assertEqual(said["pieces"], 4)
        await asyncio.to_thread(program.end)
        self.assertFalse(os.path.exists(program.home.path))

    async def test_its_last_words_are_in_the_error_of_each_call(self) -> None:
        program = Program(played("dying", ECHO), make_home(None), None)
        calls = [program.call("nothing", {}), program.call("die", {})]
        for error in await asyncio.gather(*calls, return_exceptions=True):
            self.assertIsInstance(error, SessionGoneError)
            self.assertIn("out of paper", str(error))
        with self.assertRaises(SessionGoneError):
            await program.call("echo", {})
        program.end()

    async def test_a_servo_that_is_not_right_is_said(self) -> None:
        old = '\n    say(id=id, result=dict(version="0.1.0"))'
        for servo, kind in [
            (played("old", old), WrongServoError),
            (played("ends", "\n    sys.exit(1)"), NoServoError),
            (str(Path(PLACE.name, "missing")), NoServoError),
            ("no-such-servo", NoServoError),
        ]:
            with self.assertRaises(kind):
                await agent(servo).run("hi")

    async def test_an_agent_that_nobody_has_any_more_ends_its_servo(self) -> None:
        one = talking("unused")
        session = await one.session()
        program = one._running._program
        assert program is not None
        del one
        gc.collect()
        self.assertTrue(is_running(program._process.pid))
        self.assertEqual((await session.run("still there")).output, "still there")
        del session
        for _ in range(100):
            gc.collect()
            if not is_running(program._process.pid):
                return
            await asyncio.sleep(0.05)
        self.fail("it runs on")

    async def test_an_interrupt_reaches_a_run_that_is_not_sent_yet(self) -> None:
        async with talking("interrupted") as one, one.session() as session:
            first = asyncio.create_task(session.run("wait"))
            await asyncio.sleep(0)
            await session.interrupt()
            with self.assertRaises(RunInterruptedError):
                await first
            running = session.stream("wait")
            waits = asyncio.create_task(session.run("never"))
            after = asyncio.create_task(session.run("after"))
            # Canceling one that waits is not for the one that runs.
            with self.assertRaises(asyncio.TimeoutError):
                await asyncio.wait_for(waits, 0.1)
            self.assertFalse(running._task.done())
            with self.assertRaises(asyncio.TimeoutError):
                await asyncio.wait_for(running.result(), 0.1)
            with self.assertRaises(RunInterruptedError):
                await running.result()
            self.assertEqual((await after).output, "after")

    async def test_an_interrupt_does_not_wait_for_a_servo_that_starts(self) -> None:
        async with agent(played("slow", f"\n    time.sleep(1){HELLO}")) as one:
            before = time.monotonic()
            run = one.stream("hi")
            await asyncio.sleep(0.1)
            run.interrupt()
            with self.assertRaises(RunInterruptedError):
                await run.result()
            self.assertLess(time.monotonic() - before, 0.9)

    async def test_an_answer_that_the_question_does_not_take_is_taken_back(self) -> None:
        async with talking("asking", on_question=lambda _: "something else") as one:
            await asyncio.wait_for(one.run("ask"), 5)

    async def test_an_answer_is_given_also_when_servo_ends_before_it_is_counted(self) -> None:
        result = await agent(played("leaving", SESSION.replace("spending()", "sys.exit()"))).run(
            "x"
        )
        self.assertEqual(result.output, "x")

    async def test_a_session_says_when_it_is_used_in_another_loop(self) -> None:
        async with talking("loops") as one, one.session() as session:
            with self.assertRaisesRegex(RuntimeError, "event loop"):
                await asyncio.to_thread(asyncio.run, session.run("x"))


class SyncTest(unittest.TestCase):
    def test_one_servo_serves_one_event_loop_after_the_other(self) -> None:
        one = talking("sync")
        self.assertEqual(one.run_sync("a").output, "a")
        program = one._running._program
        self.assertEqual(one.run_sync("b").output, "b")
        self.assertIs(one._running._program, program)
        asyncio.run(one.close())

    def test_a_program_ends_while_a_function_still_waits(self) -> None:
        servo = played("ending", SESSION.replace("spending()", "say(id=id, result={})"))
        code = f"""
import asyncio, time
from servo_agent_sdk import Agent
def wait(_): time.sleep(600)
agent = Agent("x", model="a/b", api_key="k", servo={servo!r}, on_question=wait)
async def main():
    try: await asyncio.wait_for(agent.run("ask"), 0.5)
    except asyncio.TimeoutError: print("over")
asyncio.run(main())"""
        self.assertEqual(self.run_code(code), "over\n")

    def test_a_program_that_cannot_be_started_is_an_error(self) -> None:
        code = f"""
import os
from servo_agent_sdk import Agent, NoServoError
agent = Agent("x", model="a/b", api_key="k", servo={played("files", HELLO)!r})
import asyncio
async def main():
    files = []
    try:
        while True: files.append(os.open("/dev/null", os.O_RDONLY))
    except OSError: pass
    try: await agent.run("hi")
    except NoServoError as error: print("none")
asyncio.run(main())"""
        self.assertEqual(self.run_code(code, "ulimit -n 64; "), "none\n")

    def run_code(self, code: str, before: str = "") -> str:
        ran = subprocess.run(
            ["/bin/sh", "-c", f'{before}exec "$0" -c "$1"', sys.executable, code],
            env={**os.environ, "PYTHONPATH": str(PACKAGE / "src")},
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(ran.returncode, 0, ran.stderr)
        return ran.stdout


if __name__ == "__main__":
    unittest.main()
