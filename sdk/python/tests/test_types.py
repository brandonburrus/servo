"""What fits a type, and the tools and answers that are made of that."""

from __future__ import annotations

import asyncio
import enum
import logging
import threading
import unittest
from collections.abc import Callable
from dataclasses import dataclass, field
from dataclasses import make_dataclass as create_dataclass
from typing import Annotated, Any, Literal, TypedDict

from pydantic import BaseModel, Field, create_model
from typing_extensions import NotRequired

from servo_agent_sdk import (
    Agent,
    Call,
    Hooks,
    InvalidAgentError,
    Limits,
    Mcp,
    Memory,
    RunResult,
    SearchService,
    Web,
    subtool,
    tool,
)
from servo_agent_sdk._calling import Stop
from servo_agent_sdk._json_schema import plain, strict, without_nulls
from servo_agent_sdk._options import together, wire_reply
from servo_agent_sdk._shape import DoesNotFit, shape_of
from servo_agent_sdk._tool import run_tool, tool_of


class Kind(enum.Enum):
    ROAD = "road"
    CITY = "city"


@dataclass
class Part:
    name: str
    count: Annotated[int, "How many of it."] = 1


@dataclass
class Bike:
    kind: Kind
    parts: list[Part]
    weight: float | None
    notes: dict[str, str] = field(default_factory=dict)


class Triage(BaseModel):
    urgent: bool
    summary: str
    score: int | None = Field(default=None, ge=1, description="How bad it is.")
    parts: list[One | Two] = []


class One(BaseModel):
    kind: Literal["one"]
    note: str = "none"


class Two(BaseModel):
    kind: Literal["two"]
    note: str = "none"
    more: None


class Node(BaseModel):
    name: str
    below: list[Node] = []


@dataclass
class Cat:
    name: str


@dataclass
class Dog:
    name: str
    breed: str


class Trip(TypedDict):
    to: str
    day: NotRequired[Literal[1, 2]]


def answer(kind: Any, value: Any) -> Any:
    """What comes of the answer `value` to the question for a `kind`."""
    shape = shape_of(kind, "the answer")
    return shape.read(without_nulls(value, plain(shape.schema)))


def called(one: Any, arguments: dict[str, Any], sub: str | None = None, context: Any = None) -> Any:
    made = tool_of(one)

    async def run() -> Any:
        asked = {"command": made.name, "subcommand": sub, "arguments": arguments}
        return await run_tool([made], asked, context, Stop())

    return asyncio.run(run())


class TypesTest(unittest.TestCase):
    def test_a_type_is_written_for_every_provider_and_read_back(self) -> None:
        schema = strict(plain(shape_of(Bike, "x").schema))
        self.assertEqual(schema["required"], ["kind", "parts", "weight", "notes"])
        self.assertIs(schema["additionalProperties"], False)
        self.assertEqual(schema["properties"]["kind"], {"enum": ["road", "city"], "type": "string"})
        part = {"name": "bell", "count": None}
        bike = {"kind": "city", "parts": [part], "weight": None, "notes": None}
        self.assertEqual(answer(Bike, bike), Bike(Kind.CITY, [Part("bell")], None))
        self.assertEqual(answer(Trip, {"to": "Rome", "day": None}), {"to": "Rome"})

    def test_a_model_of_pydantic_is_written_and_read_by_it(self) -> None:
        schema = strict(plain(shape_of(Triage, "x").schema))
        score = str(schema["properties"]["score"])
        self.assertNotIn("minimum", score)
        self.assertIn("at least 1", score)
        parts = [{"kind": "one", "note": None}, {"kind": "two", "note": None, "more": None}]
        made = answer(Triage, {"urgent": True, "summary": "x", "score": None, "parts": parts})
        both: list[One | Two] = [One(kind="one"), Two(kind="two", more=None)]
        self.assertEqual(made, Triage(urgent=True, summary="x", parts=both))
        with self.assertRaises(DoesNotFit) as wrong:
            answer(Triage, {"urgent": True, "summary": "x", "score": 0, "parts": []})
        self.assertEqual(wrong.exception.errors[0].path, "score")

    def test_two_models_of_one_name_are_told_apart(self) -> None:
        def other() -> type[BaseModel]:
            class One(BaseModel):
                size: int

            class Holder(BaseModel):
                one: One

            return Holder

        made = other()

        @dataclass
        class Both:
            triage: Triage
            other: Any

        Both.__annotations__.update(triage=Triage, other=made)
        schema = shape_of(Both, "x").schema
        self.assertLessEqual({"One", "One2", "Two"}, set(schema["$defs"]))
        self.assertIn("#/$defs/One2", str(schema["properties"]["other"]))

    def test_one_of_several_types_is_the_one_that_was_written(self) -> None:
        dog = {"name": "Rex", "breed": "lab"}
        self.assertEqual(answer(Cat | Dog, dog), Dog("Rex", "lab"))
        self.assertIs(type(shape_of(float | int, "x").read(3)), int)

    def test_definitions_that_only_look_the_same_stay_apart(self) -> None:
        def item(kind: Any) -> Any:
            inner = create_model("Kind", at=(kind, ...))
            return create_model("Holder", item=(create_model("Item", kind=(inner, ...)), ...))

        both = create_dataclass("Both", [("one", item(int)), ("two", item(str))])
        schema = shape_of(both, "x").schema
        for name, kind in (("one", "integer"), ("two", "string")):
            at = schema["properties"][name]["properties"]["item"]
            for field_name in ("kind", "at"):
                at = schema["$defs"][at["$ref"][8:]]["properties"][field_name]
            self.assertEqual(at["type"], kind)

    def test_an_answer_that_has_itself_in_it_is_an_object_at_its_root(self) -> None:
        schema = strict(plain(shape_of(Node, "x").schema))
        self.assertEqual((schema["type"], "$ref" in schema), ("object", False))
        made = answer(Node, {"name": "a", "below": [{"name": "b", "below": None}]})
        self.assertEqual(made, Node(name="a", below=[Node(name="b")]))

    def test_what_has_no_schema_is_an_error_of_the_agent(self) -> None:
        class Broken(BaseModel):
            at: Nowhere  # type: ignore[name-defined] # noqa: F821

        for kind in (dict[int, str], Broken):
            with self.assertRaises(InvalidAgentError):
                shape_of(kind, "x")

    def test_what_does_not_fit_says_where(self) -> None:
        for value, path in [
            ({"kind": "boat", "parts": [], "weight": 1}, "kind"),
            ({"kind": "road", "parts": [{"name": "x"}, {"name": 3}], "weight": 1}, "parts.1.name"),
            ({"kind": "road", "parts": []}, "weight"),
        ]:
            with self.assertRaises(DoesNotFit) as wrong:
                shape_of(Bike, "x").read(value)
            self.assertEqual(wrong.exception.errors[0].path, path)
        for kind, value in [(int, True), (bool, 1), (Literal[1], True), (list[str], "ab")]:
            with self.assertRaises(DoesNotFit):
                shape_of(kind, "x").read(value)

    def test_the_fields_of_one_object_are_brought_to_one_place(self) -> None:
        def own(name: str) -> dict[str, Any]:
            return {"properties": {name: {"type": "string"}}, "required": [name]}

        choice = strict(plain({"type": "object", **own("id"), "anyOf": [own("a"), own("b")]}))
        names = [sorted(one["properties"]) for one in choice["anyOf"]]
        self.assertEqual(names, [["a", "id"], ["b", "id"]])
        defs = {"a": {"type": "object", **own("a")}}
        every = plain({"allOf": [{"$ref": "#/$defs/a"}, own("b")], "$defs": defs})
        self.assertEqual(sorted(every["properties"]), ["a", "b"])
        # One that has itself in it comes to an end.
        around = {"a": {"$ref": "#/$defs/a", **own("a")}}
        plain({"$ref": "#/$defs/a", **own("x"), "$defs": around})


class ToolTest(unittest.TestCase):
    def test_a_function_gets_what_its_types_say(self) -> None:
        @dataclass
        class Local:
            size: int

        @tool
        def find_bike(
            kind: Kind,
            call: Call[str],
            local: Local,
            count: Annotated[int, Field(le=3, description="How many.")] = 2,
        ) -> Any:
            """Find a bike.

            It has to be there.
            """
            return {"got": [kind, local, count, call.context]}

        told = tool_of(find_bike).told
        self.assertEqual(told["name"], "find-bike")
        self.assertEqual(told["about"], "Find a bike.\n\nIt has to be there.")
        self.assertEqual(told["input"]["required"], ["kind", "local"])
        self.assertEqual(told["input"]["properties"]["count"]["description"], "How many.")
        self.assertEqual(told["input"]["properties"]["count"]["default"], 2)
        given = {"kind": "road", "local": {"size": 3}}
        done = called(find_bike, given, context="Ada")
        self.assertEqual(done, {"text": '{"got":["road",{"size":3},2,"Ada"]}'})
        wrong = called(find_bike, {**given, "count": 9})
        self.assertTrue(wrong["is_error"])
        self.assertIn("count: ", wrong["text"])

    def test_a_parameter_has_any_name_and_can_be_left_out(self) -> None:
        @tool
        def book(
            stop: str,
            function: int,
            size: Literal["s", "m"] | None = None,
            count: Annotated[int | None, Field(ge=1), "How many."] = None,
        ) -> str:
            """Book."""
            return f"{stop} {function} {size} {count}"

        takes = tool_of(book).told["input"]["properties"]
        # Servo makes a flag of what is one type.
        self.assertEqual(takes["size"], {"enum": ["s", "m"], "type": "string"})
        self.assertEqual(takes["count"]["type"], "integer")
        self.assertEqual(takes["count"]["description"], "How many.")
        done = called(book, {"stop": "x", "function": 1, "size": "m"})
        self.assertEqual(done, {"text": "x 1 m None"})

    def test_a_method_can_name_its_class(self) -> None:
        @tool
        class Shelf:
            """A shelf."""

            def other(self) -> Shelf:
                return self

            @subtool
            def show(self) -> str:
                """Show it."""
                return "shown"

        self.assertEqual(called(Shelf, {}, "show"), {"text": "shown"})

    def test_what_is_not_json_does_not_reach_the_model(self) -> None:
        @tool
        def odd() -> Any:
            """Odd."""
            return float("nan")

        with self.assertLogs("servo_agent_sdk", logging.ERROR):
            self.assertEqual(called(odd, {}), {"text": "the tool failed", "is_error": True})

    def test_the_methods_of_an_object_are_its_subcommands(self) -> None:
        @tool(asks=True)
        class BikeShop:
            """Sell bikes."""

            def __init__(self, stock: int) -> None:
                self.stock = stock

            @subtool
            async def sell(self, count: int) -> int:
                """Sell some."""
                self.stock -= count
                return self.stock

        made = BikeShop(5)
        told = tool_of(made).told
        self.assertEqual((told["name"], told["subtools"][0]["asks"]), ("bike-shop", True))
        self.assertEqual(called(made, {"count": 2}, "sell"), {"text": "3"})
        with self.assertRaisesRegex(InvalidAgentError, "bike-shop has to be given as an object"):
            tool_of(BikeShop)

    def test_what_cannot_be_a_tool_says_which_and_why(self) -> None:
        def bare() -> None: ...

        def untyped(a) -> None:  # type: ignore[no-untyped-def]
            """Untyped."""

        def odd(a: threading.Thread) -> None:
            """Odd."""

        def rest(*a: int) -> None:
            """Rest."""

        cases: list[tuple[Callable[..., None], str]] = [
            (bare, "bare needs a docstring"),
            (untyped, "parameter a of the tool untyped needs a type"),
            (odd, "parameter a of the tool odd: no schema follows"),
            (rest, "has no name to give it by"),
        ]
        for function, why in cases:
            with self.assertRaisesRegex(InvalidAgentError, why):
                Agent("x", tools=[tool(function)])
        with self.assertRaisesRegex(InvalidAgentError, "needs @tool"):
            Agent("x", tools=[print])
        with self.assertRaisesRegex(InvalidAgentError, "is a list"):
            Web(allow_hosts="example.com")

    def test_only_the_log_has_what_went_wrong(self) -> None:
        @tool
        def bad() -> None:
            """Bad."""
            raise SystemExit("secret")

        with self.assertLogs("servo_agent_sdk", logging.ERROR) as logs:
            done = called(bad, {})
        self.assertEqual(done, {"text": "the tool failed", "is_error": True})
        self.assertIn("secret", logs.output[0])


class AgentTest(unittest.TestCase):
    def test_a_limit_that_is_none_is_refused_and_two_keys_are(self) -> None:
        agent = Agent("x", model="a/b", api_key="SECRET", servo="/no/servo")
        bad: list[Any] = [
            {"requests": None},
            {"requests": 1.5},
            {"tokens": -1},
            {"seconds": float("nan")},
        ]
        for limits in bad:
            below = Agent("y", about="Y.", instructions="Y.", limits=Limits(**limits))
            for one in (agent.clone(limits=Limits(**limits)), agent.clone(agents=[below])):
                with self.assertRaisesRegex(InvalidAgentError, "is no (whole )?number"):
                    one.run_sync("hi")
        with self.assertRaisesRegex(InvalidAgentError, "NO_SUCH_KEY"):
            agent.clone(api_key_env="NO_SUCH_KEY").run_sync("hi")
        with self.assertRaisesRegex(InvalidAgentError, "both"):
            Agent("x", model="a/b", api_key="k", api_key_env="K")
        below = Agent("y", about="Y.", instructions="Y.", hooks=Hooks(run_end=print))
        with self.assertRaisesRegex(InvalidAgentError, "hooks of its own"):
            agent.clone(agents=[below]).run_sync("hi")

    def test_no_key_is_shown_where_one_of_these_is_written_to_a_log(self) -> None:
        search = SearchService.exa("SECRET")
        web = Web(search=search)
        server = Mcp.http("shop", "https://x.example", headers={"Authorization": "SECRET"})
        agent = Agent("x", model="a/b", api_key="SECRET", tools=[web, server])
        for one in (agent, agent._options, search, web, server):
            self.assertNotIn("SECRET", repr(one))

    def test_the_notes_of_a_user_need_to_know_whose_they_are(self) -> None:
        for user in ("", None, 7):
            with self.assertRaises(InvalidAgentError):
                Memory.for_user(user)  # type: ignore[arg-type]

    def test_an_answer_is_given_as_the_question_has_room_for_it(self) -> None:
        colors = ["red", "blue"]
        own = {"answered_choices": {"choices": [], "context": "red, blue"}}
        self.assertEqual(
            wire_reply("red", colors, False), {"answered_choices": {"choices": ["red"]}}
        )
        self.assertEqual(wire_reply(colors, colors, False), own)
        self.assertEqual(
            wire_reply(colors, colors, True), {"answered_choices": {"choices": colors}}
        )
        self.assertEqual(wire_reply("56 cm", [], False), {"answered": "56 cm"})
        self.assertEqual(wire_reply(" ", [], False), "declined")
        self.assertEqual(together(["unavailable", "declined"]), "declined")
        self.assertEqual(
            together(["declined", {"answered": "x"}]), {"answered_steps": [None, {"answered": "x"}]}
        )


async def types(agent: Agent) -> None:
    """Only has to fit its types."""
    text: RunResult[str] = await agent.run("x")
    triage: RunResult[Triage] = await agent.run("x", output=Triage)
    async with agent.clone(instructions="y").session(context=1) as session:
        bike: Bike = (await session.run(text.output, output=Bike)).output
    print(triage.output.urgent, bike.kind)


if __name__ == "__main__":
    unittest.main()
