"""The cases of `tests/agents_in_languages.rs` for the Python SDK. Each prints what came of it as
JSON, in the words that every language uses, and ends by itself."""

from __future__ import annotations

import asyncio
import json
import os
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Annotated, Any

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "sdk/python/src"))

from servo_agent_sdk import (  # noqa: E402
    Agent,
    AgentError,
    AgentLoop,
    Call,
    Change,
    Command,
    ContextFiles,
    Hooks,
    Jobs,
    Limits,
    Mcp,
    Memory,
    ModelBefore,
    Output,
    Permission,
    Question,
    Refuse,
    RunEnd,
    SearchService,
    Shell,
    Text,
    ToolAfter,
    ToolBefore,
    ToolError,
    Web,
    subtool,
    tool,
)

PLACE = Path(os.environ["PLACE"])
OURS = {
    "servo": os.environ["SERVO"],
    "api_key": "key-of-the-shop",
    "settings": {"providers.mock.base_url": os.environ["MODEL"]},
}
USUAL: dict[str, Any] = {"model": "mock/scenario", "instructions": "You answer for a shop.", **OURS}


def shop(**more: Any) -> Agent:
    """One that runs on any system, since it needs no sandbox."""
    return Agent("shop", **{**USUAL, "shell": Shell.scratch(unsandboxed=True), **more})


Id = Annotated[int, "The number of the order."]


@tool
def find_order(id: Id) -> str:
    """Find one order."""
    return f"order {id}"


async def failure(work: Any) -> list[str]:
    """What went wrong, by the name of its kind."""
    try:
        await work
    except AgentError as error:
        # The name that Python has for something else already.
        kind = type(error).__name__.replace("RunInterrupted", "Interrupted")
        return [kind, str(error)]
    return ["nothing"]


async def kind_of(work: Any) -> str:
    return (await failure(work))[0]


MOOD = {
    "type": "object",
    "properties": {"happy": {"type": "boolean"}, "score": {"type": "integer", "minimum": 1}},
    "required": ["happy"],
}


def researcher(**more: Any) -> Agent:
    given = {"about": "Finds things out.", "instructions": "You look things up.", **more}
    return Agent("researcher", **given)


@dataclass
class Customer:
    name: str


@dataclass
class Order:
    order: int
    of: str


async def tools() -> Any:
    @tool(name="find-order")
    async def find(id: Id, call: Call[Customer]) -> Order:
        """Find one order."""
        return Order(id, call.context.name)

    @tool
    class Shop:
        """Run the shop."""

        @subtool
        def open(self) -> str:
            """Open it."""
            return "open"

        @subtool
        def close(self) -> None:
            """Close it."""
            raise ToolError("it is noon")

    @tool
    def bad() -> None:
        """Bad."""
        raise ValueError("secret detail")

    @tool
    def long() -> str:
        """Long."""
        return "ü€" * 300_000

    agent = shop(tools=[find, Shop(), bad, long])
    async with agent.session(context=Customer("Ada")) as session:
        run = session.stream("Where is it?")
        commands: list[Any] = []
        text = ""
        async for event in run:
            if isinstance(event, Command):
                commands.append(event.line)
            elif isinstance(event, Output):
                commands.append(event.exit_code)
            elif isinstance(event, Text):
                text += event.text
        result = await run.result()
        again = await session.run("Thanks")
        return {
            "commands": commands,
            "text": text,
            "output": result.output,
            "requests": [result.usage.requests, again.usage.requests],
            "isSameSession": again.session == session.id,
            "again": again.output,
        }


async def lists() -> None:
    await shop(skills=[PLACE / "skills"], on_question=lambda _: None).run("hi")
    await shop().run("hi")
    shell = Shell.scratch(unsandboxed=True)
    await AgentLoop("shop", model="mock/scenario", shell=shell, **OURS).run("hi")


async def typed() -> Any:
    params = {"providers.mock.capabilities.request_params": ["response_format"]}
    async with shop().clone(settings=params).session() as session:
        await session.run("hi")
        result = await session.run("how are they?", output=MOOD)
        wrong = await failure(session.run("and now?", output=MOOD))
        await session.run("bye")
        return {"output": result.output, "wrong": wrong}


async def ends() -> Any:
    @tool
    def go() -> None:
        """Go."""

    agent = shop(limits=Limits(requests=3), tools=[go])
    session = await agent.session()
    limit = await kind_of(session.run("go on"))
    failed = await kind_of(session.run("again"))
    run = session.stream("once more")
    await asyncio.sleep(0.2)
    run.interrupt()
    interrupted = await kind_of(run.result())
    late = await kind_of(shop(limits=Limits(seconds=0.3)).run("slowly"))
    never = agent.stream("never")
    never.interrupt()
    aborted = await kind_of(never.result())
    await session.close()
    return {
        "limit": limit,
        "failed": failed,
        "interrupted": interrupted,
        "late": late,
        "aborted": aborted,
        "closed": await kind_of(session.run("hi")),
    }


async def stops() -> Any:
    begun = stopped = 0

    @tool
    async def hold() -> None:
        """Wait."""
        nonlocal begun, stopped
        begun += 1
        try:
            await asyncio.sleep(600)
        finally:
            stopped += 1

    async def until(count: int) -> None:
        while begun < count:
            await asyncio.sleep(0.01)

    async with shop(tools=[hold]).session() as session:
        run = session.stream("wait")
        await until(1)
        await session.interrupt()
        interrupted = await kind_of(run.result())
        async for event in session.stream("wait"):
            if isinstance(event, Command):
                await until(2)
                break
        result = await session.run("and now?")
        return {"interrupted": interrupted, "output": result.output, "stopped": stopped}


async def asks() -> Any:
    ran = 0

    @tool(asks=True)
    def refund(id: Id) -> int:
        """Give money back."""
        nonlocal ran
        ran += 1
        return id

    def decide(asked: Permission[None]) -> bool | Refuse:
        if "9" in asked.line:
            raise ValueError("a bug of the program's")
        return "id: 1" in "\n".join(asked.about) or Refuse("only the first")

    async def answer(asked: Question[None]) -> Any:
        return asked.choices[1:]

    silent = shop(tools=[refund])
    await silent.clone(on_permission=decide, on_question=answer).run("both")
    await silent.run("one")
    return {"ran": ran}


async def questions() -> Any:
    def answer(asked: Question[None]) -> Any:
        if asked.text == "Which color?":
            return asked.choices[1:]
        return "56 cm" if asked.text == "Which size?" else None

    return (await shop(on_question=answer).run("go")).output


async def resume() -> Any:
    home = PLACE / "home"
    first = shop(home=home)
    session = await first.session()
    await session.run("remember this")
    open = await failure(first.resume(session.id))
    await first.close()
    async with shop(home=home).resume(session.id) as resumed:
        result = await resumed.run("and this")
    return {"open": open[1], "output": result.output, "requests": result.usage.requests}


async def sandbox() -> Any:
    return (await Agent("shop", **USUAL, tools=[find_order]).run("look around")).output


async def workspace() -> Any:
    asked: list[str] = []

    def decide(one: Permission[None]) -> bool:
        asked.append(one.line)
        return "refused" not in one.line

    shell = Shell.workspace(PLACE / "work")
    agent = shop(tools=[find_order], shell=shell, on_permission=decide)
    await agent.run("work")
    shell = Shell.workspace(PLACE / "work", read_only=True)
    await agent.clone(shell=shell, permissions="all").run("again")
    return asked


async def refused() -> Any:
    def mine(name: str) -> Any:
        @tool(name=name)
        def one() -> str:
            """Mine."""
            return "mine"

        return one

    def one(**more: Any) -> Agent:
        return shop(agents=[researcher(**more)])

    agents = {
        "model": shop(model=None),
        "servo": shop(servo="/no/servo"),
        "name": shop(tools=[mine("test")]),
        "key": shop(api_key=None, api_key_env="NO_SUCH_KEY"),
        "read-only": shop(shell=Shell.workspace(PLACE / "missing")),
        "host": shop(shell=Shell.scratch(allow_hosts=["http://a b"])),
        "files": shop(tools=[ContextFiles()]),
        "memory": shop(tools=[Memory.shared(), mine("memory")]),
        "search": shop(tools=[Web(search=SearchService.exa(""))]),
        "program": shop(tools=[Mcp.program("shop", "./server")]),
        "url": shop(tools=[Mcp.http("shop", "http://shop.example/")]),
        "instructions": one(instructions=""),
        "hooks": one(hooks=Hooks(run_end=print)),
        "shell": one(shell=Shell.workspace(PLACE)),
        "another tool": shop(tools=[mine("x1")], agents=[researcher(tools=[mine("x1")])]),
    }
    return {name: ": ".join(await failure(agent.session())) for name, agent in agents.items()}


async def below() -> Any:
    @tool
    def opening_hours() -> str:
        """Say when."""
        return "9 to 6"

    server = Mcp.program("shop", os.environ["MCP"])
    other = researcher(tools=[find_order, Web(), server])
    result = await shop(tools=[opening_hours], agents=[other]).run("Where is it?")
    return {"output": result.output, "requests": result.usage.requests}


async def hooks() -> Any:
    seen: list[str] = []

    def tool_before(at: ToolBefore[Customer]) -> Change | Refuse | None:
        seen.append(f"{at.context.name} {'below' if at.subagent else 'above'}: {at.line}")
        if at.line == "echo secret":
            return Change("echo a secret")
        return Refuse("nothing is deleted here") if at.line.startswith("rm") else None

    async def tool_after(at: ToolAfter[Customer]) -> Change | None:
        seen.append(f"after {at.line}: {at.exit_code}")
        return Change(at.text.replace("secret", "[gone]")) if "secret" in at.text else None

    def model_before(at: ModelBefore[Customer]) -> None:
        if at.messages <= 2:
            seen.append(at.model)

    async def run_end(at: RunEnd[Customer]) -> None:
        seen.append(f"{at.output} {at.usage.requests}")

    hooks = Hooks(tool_before, tool_after, model_before, run_end)
    await shop(agents=[researcher()], hooks=hooks).run("go", context=Customer("Ada"))
    return seen


async def failing_hooks() -> Any:
    def fail(_: object) -> None:
        raise ValueError("as it may")

    await shop(hooks=Hooks(tool_before=fail)).run("go")
    end: list[str] = []

    def model_before(at: ModelBefore[None]) -> Refuse | None:
        return Refuse("that is enough") if at.messages > 2 else None

    def run_end(at: RunEnd[None]) -> None:
        end.append(str(at.error))
        fail(at)

    hooks = Hooks(tool_after=fail, model_before=model_before, run_end=run_end)
    error = await failure(shop(hooks=hooks).run("go"))
    return {"error": error, "isSame": end == error[1:]}


async def memory() -> Any:
    shared = shop(home=PLACE / "home")
    outputs = []
    for user in ("ada@shop.example", "ada@shop.example", "bob@shop.example"):
        result = await shared.clone(tools=[Memory.for_user(user)]).run("hi")
        outputs.append(result.output)
    outputs.append((await shared.clone(tools=[Memory.shared()]).run("hi")).output)
    return outputs


async def jobs() -> Any:
    async with shop(permissions="all", tools=[Jobs()]).session() as session:
        built = await session.run("build it")
        return [built.output, (await session.run("what runs?")).output]


async def web() -> None:
    await shop(tools=[Web(allow_hosts=["docs.shop.example"])]).run("read")
    await shop(tools=[Web(search=SearchService.exa("key-of-exa"))]).run("read")


async def context_files() -> None:
    shell = Shell.workspace(PLACE / "work", unsandboxed=True)
    await shop(shell=shell, tools=[ContextFiles()]).run("go")


async def killed() -> None:
    """It is killed in the middle of this."""
    shell = Shell.workspace(PLACE, unsandboxed=True)
    await shop(shell=shell, permissions="all", tools=[Jobs()]).run("run")


CASES = (
    tools,
    lists,
    typed,
    ends,
    stops,
    asks,
    questions,
    resume,
    sandbox,
    workspace,
    refused,
    below,
    hooks,
    failing_hooks,
    memory,
    jobs,
    web,
    context_files,
    killed,
)

case = {one.__name__: one for one in CASES}[sys.argv[1]]
print(json.dumps(asyncio.run(case()), ensure_ascii=False))
