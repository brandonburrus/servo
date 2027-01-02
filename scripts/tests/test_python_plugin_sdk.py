"""The SDK for plugins in Python, as the program of one that Servo talks to."""

import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

SDK = Path(__file__).parents[2] / "cli/assets/plugin-sdk/python"

PLUGIN = '''
import asyncio, subprocess, time
from typing import Annotated, Any, Dict, List, Literal, Optional
from servo_agent_plugin_sdk import *

stopped = []

@action(reads=True)
def double(number: int, context):
    """Twice as much"""
    return {"number": number * 2, "canvas": context.canvas.name}

async def opened(context, team: str = "all"):
    await context.canvas.update({"team": team})
    return CanvasAddress("http://127.0.0.1:1/", title=team)

@tool
def everything(text: str, number: float, yes: bool, many: List[int], of: Dict[str, str],
               maybe: Optional[int] = None, one: Annotated[Literal["a", "b"], "Which"] = "a"):
    """All of it"""
    return [text, number, yes, many, of, maybe, one]

@tool
async def waits(context):
    """Until it is stopped"""
    try:
        await asyncio.sleep(60)
    finally:
        stopped.append("waits")

@tool
def sleeps(context):
    """Until it is stopped"""
    context.stopped.wait(60)
    stopped.append("sleeps")

@tool
def told():
    """What was stopped"""
    subprocess.run(["echo", "not for Servo"])
    print("nor this")
    return sorted(stopped)

@tool
def first(): "The first"; return "1 \\u2028 2"

@tool(tools=[first])
def several(): "Some"

def guard(call):
    return "not an answer" if call.line == "odd" else None

def answers(request, at):
    if request.model == "busy":
        raise ProviderError("later", status=429, retry_after=7)
    if request.model == "broken":
        raise OSError("it broke")
    yield {"type": "text", "text": f"{request.messages[0]['role']} {at.api_key}"}
    yield {"type": "usage", "input": 3, "output": 2}
    yield {"type": "end", "reason": "length"}

async def slowly(request, at):
    yield {"type": "text", "text": "slowly"}

async def signed(at):
    return ProviderAt(headers={"x-team": "blue"})

def opens(at):
    def close():
        with open(at.temp, "a") as closed:
            closed.write("closed\\n")
    def stop(run, signal):
        raise PluginError(f"{run} {signal}")
    if at.network == "off":
        raise PluginError("no such thing")
    return OpenSandbox(["docker", "exec", "box"], without=["HOME"], stop=stop, close=close)

async def main():
    session = await join_session(
        tools=[everything, waits, sleeps, told, several], hooks=Hooks(tool_before=guard),
        canvases=[Canvas(name="live", about="Live", open=opened, actions=[double]),
                  Canvas(name="page", about="Page", page="page", icon="star",
                         open=lambda: {"a": 1})],
        providers=[Provider("acme", ask=answers, models=lambda at: ["a", ProviderModel("b")]),
                   Provider("slow", ask=slowly),
                   Provider("corp", speaks="messages", connect=signed)],
        sandboxes=[Sandbox("box", "A box", opens)],
    )
    session.on("turn.ended", lambda it: 1 / 0)
    await session.closed()

asyncio.run(main())
'''


class Plugin:
    def __init__(self, text: str = PLUGIN) -> None:
        self.folder = tempfile.TemporaryDirectory()
        file = Path(self.folder.name) / "plugin.py"
        file.write_text(text)
        env = {**os.environ, "PYTHONPATH": str(SDK), "SERVO_PLUGIN_PROTOCOL": "1"}
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        self.program = subprocess.Popen(
            [sys.executable, str(file)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
        )
        self.last = 0

    def say(self, message: dict) -> None:
        self.program.stdin.write(json.dumps({"jsonrpc": "2.0", **message}).encode() + b"\n")
        self.program.stdin.flush()

    def hear(self) -> dict:
        line = self.program.stdout.readline()
        assert line, self.program.stderr.read().decode()
        return json.loads(line)

    def ask(self, method: str, params: dict) -> int:
        self.last += 1
        self.say({"id": self.last, "method": method, "params": params})
        return self.last

    def tool(self, command: str, **more: object) -> int:
        return self.ask("tool.run", {"call": self.last + 1, "command": command, **more})

    def join(self) -> dict:
        join = self.hear()
        session = {"id": "s", "cwd": "/", "new": "a field of a later Servo"}
        self.say({"id": join["id"], "result": {"session": session, "servo": "1"}})
        return join

    def end(self) -> int:
        self.program.stdin.close()
        code = self.program.wait(10)
        self.program.stdout.close()
        self.program.stderr.close()
        self.folder.cleanup()
        return code


class PythonPluginSdk(unittest.TestCase):
    def setUp(self) -> None:
        self.plugin = Plugin()
        self.join = self.plugin.join()
        self.addCleanup(self.plugin.end)

    def answer(self, number: int) -> dict:
        heard = self.plugin.hear()
        self.assertEqual(heard["id"], number, heard)
        return heard.get("result", heard.get("error"))

    def test_flags_follow_from_the_types(self) -> None:
        offered = self.join["params"]
        everything = offered["tools"][0]
        self.assertEqual(
            everything["input"],
            {
                "type": "object",
                "properties": {
                    "text": {"type": "string"},
                    "number": {"type": "number"},
                    "yes": {"type": "boolean"},
                    "many": {"type": "array", "items": {"type": "integer"}},
                    "of": {"type": "object", "additionalProperties": {"type": "string"}},
                    "maybe": {"type": "integer"},
                    "one": {
                        "enum": ["a", "b"],
                        "type": "string",
                        "description": "Which",
                        "default": "a",
                    },
                },
                "required": ["text", "number", "yes", "many", "of"],
            },
        )
        self.assertEqual(offered["tools"][4]["subtools"][0]["name"], "first")
        self.assertEqual(offered["hooks"], ["tool_before"])
        given = {"text": "a", "number": 1, "yes": True, "many": [1], "of": {}}
        said = self.answer(self.plugin.tool("everything", arguments=given))
        self.assertEqual(json.loads(said["text"]), ["a", 1, True, [1], {}, None, "a"])
        said = self.answer(self.plugin.tool("several", subcommand="first"))
        self.assertEqual(said["text"], "1 \u2028 2")

    def test_what_is_stopped_ends_and_prints_go_elsewhere(self) -> None:
        for name in ("waits", "sleeps"):
            number = self.plugin.tool(name)
            time.sleep(0.1)
            self.plugin.say({"method": "cancel", "params": {"call": number}})
            self.assertEqual(self.answer(number)["message"], "it was stopped")
        time.sleep(0.1)
        said = self.answer(self.plugin.tool("told"))
        self.assertEqual(json.loads(said["text"]), ["sleeps", "waits"])

    def test_a_canvas_has_a_server_or_a_page(self) -> None:
        number = self.plugin.ask("canvas.start", {"name": "live", "input": {"team": "web"}})
        update = self.plugin.hear()
        self.assertEqual(update["params"], {"name": "live", "data": {"team": "web"}})
        self.plugin.say({"id": update["id"], "result": {}})
        opened = self.answer(number)
        self.assertEqual(opened, {"address": "http://127.0.0.1:1/", "title": "web"})
        acted = {"name": "live", "action": "double", "input": {"number": 4}}
        said = self.answer(self.plugin.ask("canvas.act", acted))
        self.assertEqual(said["result"], {"number": 8, "canvas": "live"})
        said = self.answer(self.plugin.ask("canvas.start", {"name": "page", "input": None}))
        self.assertEqual(said["result"], {"a": 1})
        self.assertEqual(self.answer(self.plugin.ask("canvas.stop", {"name": "page"})), {})

    def test_a_provider_answers_lists_and_signs_in(self) -> None:
        offered = self.join["params"]["providers"]
        self.assertEqual(offered[0], {"api": "acme", "lists": True})
        self.assertEqual(offered[2], {"api": "corp", "speaks": "messages", "lists": False})

        def asked(api: str, model: str) -> int:
            request = {"model": model, "system": "", "messages": [{"role": "user"}], "tools": []}
            params = {"call": 5, "api": api, "at": {"api_key": "k"}, "request": request}
            return self.plugin.ask("provider.ask", params)

        number = asked("acme", "a")
        part = self.plugin.hear()
        self.assertEqual(part["method"], "provider.part")
        told = {"call": 5, "part": {"type": "text", "text": "user k"}}
        self.assertEqual(part["params"], told)
        said = self.answer(number)
        self.assertEqual(said, {"usage": {"input": 3, "output": 2}, "end": "length"})
        problem = self.answer(asked("acme", "busy"))["problem"]
        self.assertEqual((problem["status"], problem["retry_after_s"]), (429, 7))
        self.assertIn("it broke", self.answer(asked("acme", "broken"))["problem"]["message"])
        number = asked("slow", "a")
        self.assertEqual(self.plugin.hear()["params"]["part"]["text"], "slowly")
        self.assertEqual(self.answer(number), {})

        at = {"call": 6, "api": "acme", "at": {}}
        models = self.answer(self.plugin.ask("provider.models", at))["models"]
        self.assertEqual([it["id"] for it in models], ["a", "b"])
        there = self.answer(self.plugin.ask("provider.connect", {**at, "api": "corp"}))
        self.assertEqual(there["headers"], {"x-team": "blue"})
        self.assertEqual(self.answer(self.plugin.ask("provider.connect", at)), {})

    def test_a_sandbox_is_opened_stops_commands_and_is_taken_down(self) -> None:
        offered = self.join["params"]["sandboxes"]
        self.assertEqual(offered, [{"mode": "box", "about": "A box"}])
        with tempfile.TemporaryDirectory() as folder:
            closed = Path(folder) / "closed"

            def opened(number: int, network: str) -> int:
                at = {"workspace": "/w", "temp": str(closed), "paths": [], "closed": []}
                at.update(network=network, hosts=[])
                params = {"call": number, "sandbox": number, "mode": "box", "at": at}
                return self.plugin.ask("sandbox.open", params)

            said = self.answer(opened(21, "open"))
            self.assertEqual(said["command"], ["docker", "exec", "box"])
            self.assertEqual((said["without"], said["stops"]), (["HOME"], True))
            self.answer(opened(22, "open"))
            self.assertEqual(self.answer(opened(23, "off"))["message"], "no such thing")

            stop = {"sandbox": 21, "run": "7", "signal": "TERM"}
            self.plugin.say({"method": "sandbox.stop", "params": stop})
            self.assertEqual(self.plugin.hear()["params"]["message"], "sandbox.stop: 7 TERM")
            self.plugin.say({"method": "sandbox.close", "params": {"sandbox": 21}})
            for _ in range(200):
                if closed.exists():
                    break
                time.sleep(0.05)
            self.assertEqual(closed.read_text(), "closed\n")
            # The other goes with the session.
            self.plugin.end()
            self.assertEqual(closed.read_text(), "closed\nclosed\n")

    def test_a_guard_that_answers_something_else_lets_nothing_through(self) -> None:
        for line, answer in (("fine", {"answer": "continue"}), ("odd", None)):
            at = {"point": "tool_before", "line": line}
            said = self.answer(self.plugin.ask("hook.run", {"call": 9, "at": at}))
            self.assertEqual(said if answer else said["code"], answer or -32000)

    def test_a_fault_in_a_listener_is_logged(self) -> None:
        self.plugin.say({"method": "event", "params": {"event": "turn.ended", "reason": "x"}})
        said = self.plugin.hear()
        self.assertEqual(said["method"], "session.log")
        self.assertIn("ZeroDivisionError", said["params"]["message"])


class PythonPluginEnds(unittest.TestCase):
    def test_it_ends_with_servo_even_while_a_thread_goes_on(self) -> None:
        for busy in (False, True):
            plugin = Plugin(PLUGIN.replace("context.stopped.wait(60)", "time.sleep(60)"))
            plugin.join()
            if busy:
                plugin.tool("sleeps")
                time.sleep(0.1)
            self.assertEqual(plugin.end(), 0)

    def test_a_parameter_without_a_type_is_named(self) -> None:
        plugin = Plugin(PLUGIN.replace("number: float", "number"))
        plugin.program.wait(10)
        error = plugin.program.stderr.read().decode()
        self.assertIn("everything: the parameter number needs a type", error)
        plugin.end()


if __name__ == "__main__":
    unittest.main()
