"""Runs one example of the guide for Python: with `await` outside a function, as the guide has it,
and with an `Agent` that reaches the scripted model, whichever model an example names."""

import ast
import asyncio
import inspect
import os
import sys
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "sdk/python/src"))

import servo_agent_sdk as sdk  # noqa: E402


class Agent(sdk.Agent):
    def __init__(self, name: str, **given: Any) -> None:
        # One below another has no model of its own in the guide, and nothing else of this.
        if "model" in given:
            given.update(
                model="mock/scenario",
                servo=os.environ["SERVO"],
                api_key="key-of-the-shop",
                settings={
                    "providers.mock.base_url": os.environ["MODEL"],
                    "providers.mock.capabilities.request_params": ["response_format"],
                },
                # The tests run on any system this way.
                shell=sdk.Shell.scratch(unsandboxed=True),
            )
        super().__init__(name, **given)


sdk.Agent = Agent  # type: ignore[misc]


def shop() -> Agent:
    """The agent that the examples go on with."""
    return Agent("support", model="openai/gpt-6.2-sol")


file = Path(sys.argv[1])
code = compile(file.read_text(), file, "exec", ast.PyCF_ALLOW_TOP_LEVEL_AWAIT)
names = {"shop": shop, "__name__": "__main__"}
if code.co_flags & inspect.CO_COROUTINE:
    asyncio.run(eval(code, names))
else:
    exec(code, names)
