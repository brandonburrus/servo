"""The commands that run in the developer's own program."""

from __future__ import annotations

import dataclasses
import datetime
import decimal
import enum
import functools
import inspect
import json
import logging
import os
import sys
import threading
import typing
import uuid
from collections.abc import Callable, Mapping, Sequence
from typing import Any, Generic, TypeVar

from ._calling import Stop, Stopped, call
from ._errors import InvalidAgentError, Misfit, ToolError, told
from ._shape import DoesNotFit, Read, Shapes, Unknown, object_of

log = logging.getLogger("servo_agent_sdk")

T = TypeVar("T")
Made = TypeVar("Made", bound=Callable[..., Any])


@dataclasses.dataclass(frozen=True)
class Call(Generic[T]):
    """One call of a tool. A function gets it as the parameter that has this type, which the model
    does not see."""

    context: T
    """What the session was given as its context. This is where the identity of a user belongs: an
    argument is written by the model, and so by whoever writes to it."""
    stopped: threading.Event = dataclasses.field(repr=False)
    """Set once the call is to stop: the run was interrupted, or the call took too long. A function
    that is not `async` has to look at it. One that is gets canceled."""


@dataclasses.dataclass
class _Marked:
    """What `@tool` and `@subtool` were given."""

    name: str | None
    about: str | None
    asks: bool
    input: Mapping[str, Any] | None
    # The names where it was written, which the types of its parameters can be among.
    around: dict[str, Any]


_TOOL = "__servo_tool__"
_SUBTOOL = "__servo_subtool__"


@typing.overload
def tool(made: Made, /) -> Made: ...
@typing.overload
def tool(
    *,
    name: str | None = None,
    about: str | None = None,
    asks: bool = False,
    input: Mapping[str, Any] | None = None,
) -> Callable[[Made], Made]: ...
def tool(
    made: Made | None = None,
    /,
    *,
    name: str | None = None,
    about: str | None = None,
    asks: bool = False,
    input: Mapping[str, Any] | None = None,
) -> Any:
    """Make a function a command of the model's, which writes `name --flag value`. On a class, each
    of its methods with `@subtool` is a subcommand.

    The docstring says what it is for: its first line in the list of commands, and the rest in
    `--help`. The types of the parameters say what it takes. `Annotated[str, "The day"]` describes
    one of them. What it returns is printed, text as it is and the rest as JSON.

    It runs with everything that this program can do, whatever the model's own commands can reach.
    The model writes the arguments, and whoever writes to the agent can talk it into any of them.

    The model reads the message of a `ToolError` that it raises, so that should hold nothing that
    the user may not read. Any other error goes to the log, and the model learns only that the tool
    failed.

    A function that is not `async` runs in a thread of its own, and two calls can run at once.

    Args:
        name: What the model calls it, in place of its own name with hyphens.
        about: What it is for, in place of its docstring.
        asks: Ask `on_permission` before each call. On a class this holds for all its subtools.
        input: A JSON Schema of an object, in place of the one that follows from the types.
    """
    around = sys._getframe(1).f_locals
    marked = _Marked(name, about, asks, input, {})

    def mark(one: Made) -> Made:
        if isinstance(one, type) and input is not None:
            raise InvalidAgentError(f"{one.__name__} is a class, so its subtools take the input")
        marked.around = _types_around(one, around)
        setattr(one, _TOOL, marked)
        return one

    return mark if made is None else mark(made)


@typing.overload
def subtool(made: Made, /) -> Made: ...
@typing.overload
def subtool(
    *,
    name: str | None = None,
    about: str | None = None,
    asks: bool = False,
    input: Mapping[str, Any] | None = None,
) -> Callable[[Made], Made]: ...
def subtool(
    made: Made | None = None,
    /,
    *,
    name: str | None = None,
    about: str | None = None,
    asks: bool = False,
    input: Mapping[str, Any] | None = None,
) -> Any:
    """Make a method of a class with `@tool` one of its subcommands, in the same way."""

    def mark(one: Made) -> Made:
        setattr(one, _SUBTOOL, _Marked(name, about, asks, input, {}))
        return one

    return mark if made is None else mark(made)


def _types_around(made: Any, around: Mapping[str, Any]) -> dict[str, Any]:
    """Of `around`, what the annotations of `made` name. Only that, so that nothing else is kept."""
    if around is getattr(made, "__globals__", None):
        return {}
    functions = [made]
    if isinstance(made, type):
        functions = [one for one in vars(made).values() if hasattr(one, _SUBTOOL)]
    words = ""
    for function in functions:
        try:
            hints = function.__annotations__.values()
        except (AttributeError, NameError):
            # Python looks at them only now from 3.14 on, and finds what is around by itself.
            continue
        words += " ".join(one for one in hints if isinstance(one, str))
    return {name: one for name, one in around.items() if name in words}


Run = Callable[[dict[str, Any], Any, Stop], "typing.Awaitable[str]"]


class Tool:
    """A tool as it is told to Servo, and the functions behind it."""

    def __init__(self, source: Any, told_as: dict[str, Any], runs: dict[str | None, Run]):
        self.source = source
        self.told = told_as
        self.runs = runs

    @property
    def name(self) -> str:
        name: str = self.told["name"]
        return name

    def is_same(self, other: Tool) -> bool:
        """Whether both are of one function, or one object."""
        if inspect.ismethod(self.source) and inspect.ismethod(other.source):
            return self.source == other.source
        return self.source is other.source


def is_tool(one: Any) -> bool:
    return hasattr(one, _TOOL)


def tool_of(one: Any) -> Tool:
    """The tool that a function or an object with `@tool` is."""
    marked: _Marked = getattr(one, _TOOL)
    if inspect.isroutine(one):
        name = marked.name or _name_of(one.__name__)
        function = _Function(one, name, marked, marked.around)
        return Tool(one, {**function.told, "name": name}, {None: function.run})

    kind = one if isinstance(one, type) else type(one)
    name = marked.name or _name_of(kind.__name__)
    try:
        # A class that needs nothing can be given as it is.
        made = one() if isinstance(one, type) else one
    except TypeError as error:
        raise InvalidAgentError(f"the tool {name} has to be given as an object: {error}") from None
    subtools, runs = [], {}
    for own in _names_in_order(kind):
        below = getattr(getattr(kind, own, None), _SUBTOOL, None)
        if below is None:
            continue
        called = below.name or _name_of(own)
        both = dataclasses.replace(below, asks=below.asks or marked.asks)
        function = _Function(getattr(made, own), f"{name} {called}", both, marked.around)
        subtools.append({**function.told, "name": called})
        runs[called] = function.run
    if not subtools:
        raise InvalidAgentError(f"the tool {name} has no method with @subtool")
    about = _about(kind, marked, name)
    told_as = {"name": name, "about": about, "input": {}, "asks": marked.asks}
    return Tool(one, {**told_as, "subtools": subtools}, typing.cast(Any, runs))


def _names_in_order(kind: type) -> Sequence[str]:
    return list(dict.fromkeys(name for one in reversed(kind.__mro__) for name in vars(one)))


def _name_of(name: str) -> str:
    """`FindOrder` and `find_order` as a command."""
    words = "".join(
        f"-{one}" if one.isupper() and at > 0 and not name[at - 1].isupper() else one
        for at, one in enumerate(name)
    )
    return words.lower().replace("_", "-").replace("--", "-").strip("-")


def _about(made: Any, marked: _Marked, name: str) -> str:
    # Not the one that a class has from those above it.
    about = marked.about or (made.__doc__ and inspect.getdoc(made))
    if not about:
        raise InvalidAgentError(f"the tool {name} needs a docstring that says what it is for")
    return about


class _Function:
    """A function that is called with the properties of an object."""

    def __init__(
        self, function: Callable[..., Any], name: str, marked: _Marked, around: dict[str, Any]
    ) -> None:
        self._function = function
        self._name = name
        self._call: str | None = None
        self._reads: dict[str, Read] = {}
        takes = list(inspect.signature(function).parameters.values())
        self._takes = {one.name for one in takes}
        self._takes_all = any(one.kind == one.VAR_KEYWORD for one in takes)
        schema = self._look_at(takes, around, marked.input)
        self.told = {"about": _about(function, marked, name), "input": schema, "asks": marked.asks}

    def _look_at(
        self,
        takes: list[inspect.Parameter],
        around: dict[str, Any],
        given: Mapping[str, Any] | None,
    ) -> dict[str, Any]:
        """Find what it takes, and write that as a schema unless one is `given`."""
        function = getattr(self._function, "__func__", self._function)
        try:
            hints = typing.get_type_hints(function, localns=around or None, include_extras=True)
        except (NameError, TypeError) as error:
            raise InvalidAgentError(f"the types of the tool {self._name}: {error}") from None
        shapes, properties, required = Shapes(), {}, []
        for one in takes:
            where = f"the parameter {one.name} of the tool {self._name}"
            hint = hints.get(one.name)
            if hint is Call or typing.get_origin(hint) is Call:
                self._call = one.name
                continue
            if given is not None:
                continue
            if one.kind in (one.VAR_POSITIONAL, one.VAR_KEYWORD, one.POSITIONAL_ONLY):
                raise InvalidAgentError(f"{where} has no name to give it by")
            if hint is None:
                raise InvalidAgentError(f"{where} needs a type")
            if type(one.default).__module__.startswith("pydantic."):
                raise InvalidAgentError(f"{where} needs its Field in Annotated[...]")
            try:
                schema, self._reads[one.name] = shapes.of(hint)
            except Unknown as error:
                raise InvalidAgentError(f"{where}: {error}") from None
            if one.default is one.empty:
                required.append(one.name)
            elif one.default is None:
                # It is left out instead.
                schema = _without_null(schema)
            elif type(one.default) in (str, int, float, bool):
                schema = {**schema, "default": one.default}
            properties[one.name] = schema
        if given is not None:
            return dict(given)
        return shapes.whole(object_of(properties, required)) if properties else {}

    async def run(self, arguments: dict[str, Any], context: Any, stop: Stop) -> str:
        given: dict[str, Any] = {}
        errors: list[Misfit] = []
        for name, value in arguments.items():
            if name == self._call or not (self._takes_all or name in self._takes):
                continue
            try:
                given[name] = self._reads[name](value) if name in self._reads else value
            except DoesNotFit as error:
                errors.extend(error.below(name).errors)
        if errors:
            raise ToolError(f"the arguments do not fit: {told(errors)}")
        if self._call is not None:
            given[self._call] = Call(context, stop.event)
        # The model names them, so none may meet a parameter of `call`.
        returned = await call(functools.partial(self._function, **given), stop)
        if returned is None:
            return ""
        if type(returned) is str:
            return returned
        return json.dumps(
            returned,
            default=_in_json,
            ensure_ascii=False,
            allow_nan=False,
            separators=(",", ":"),
        )


def _without_null(schema: dict[str, Any]) -> dict[str, Any]:
    """`schema` for what is not null. Servo makes a flag only of what is a single type."""
    choices = [one for one in schema.get("anyOf", ()) if one != {"type": "null"}]
    if len(choices) != 1:
        return schema
    rest = {key: one for key, one in schema.items() if key != "anyOf"}
    return {**_without_null(choices[0]), **rest}


def _in_json(one: Any) -> Any:
    """What `one`, which JSON has no word for, is there."""
    if hasattr(one, "model_dump"):
        return one.model_dump(mode="json")
    if dataclasses.is_dataclass(one) and not isinstance(one, type):
        return {field.name: getattr(one, field.name) for field in dataclasses.fields(one)}
    if isinstance(one, enum.Enum):
        return one.value
    if isinstance(one, (datetime.date, datetime.time)):
        return one.isoformat()
    if isinstance(one, (set, frozenset)):
        return list(one)
    if isinstance(one, (uuid.UUID, decimal.Decimal, os.PathLike)):
        return str(one)
    raise TypeError(f"{type(one).__name__} has no form in JSON")


Done = dict[str, str | bool]


async def run_tool(
    tools: Sequence[Tool], asked: Mapping[str, Any], context: Any, stop: Stop
) -> Done:
    """Run what was asked for, and say what it comes to, as Servo takes it."""
    name = asked.get("command")
    of = next((one.runs for one in tools if one.name == name), {})
    run = of.get(asked.get("subcommand"))
    if run is None:
        return {"text": "this program has no such tool", "is_error": True}
    try:
        return {"text": await run(asked.get("arguments") or {}, context, stop)}
    except ToolError as error:
        return {"text": str(error), "is_error": True}
    except Stopped:
        return {"text": "it was stopped", "is_error": True}
    except Exception:
        # The program's own log has the details, which are not for whoever writes to the agent.
        log.exception("the tool %s failed", name)
        return {"text": "the tool failed", "is_error": True}
