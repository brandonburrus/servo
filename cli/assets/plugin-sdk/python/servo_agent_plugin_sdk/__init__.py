"""The SDK for plugins of Servo.

Servo puts this beside a plugin and replaces it when the version changes, so edits here do not
last. It needs Python 3.9 or later and nothing else.
"""

# Supplied by servo.

from __future__ import annotations

import asyncio
import functools
import inspect
import json
import os
import sys
import threading
import typing
from dataclasses import asdict, dataclass, field, is_dataclass
from typing import Any, Callable, Dict, List, Literal, Mapping, Optional, Sequence, Set, Union

if sys.version_info < (3, 9):
    raise SystemExit("a plugin for Servo needs Python 3.9 or later")

__version__ = "0.0.0-servo"

__all__ = [
    "Agent",
    "AgentEnded",
    "Canvas",
    "CanvasAddress",
    "Change",
    "CommandContext",
    "CommandUi",
    "Context",
    "HookContext",
    "Hooks",
    "Message",
    "ModelAnswer",
    "ModelRequest",
    "OpenCanvas",
    "OpenSandbox",
    "PluginError",
    "Provider",
    "ProviderAt",
    "ProviderError",
    "ProviderModel",
    "ProviderRequest",
    "Ran",
    "Refuse",
    "Sandbox",
    "SandboxAt",
    "Session",
    "ToolCall",
    "ToolContext",
    "ToolResult",
    "Ui",
    "action",
    "command",
    "join_session",
    "tool",
]

_PROTOCOL = 1


class PluginError(Exception):
    """What a tool, a hook, or a slash command may raise to have only its message shown."""


class ProviderError(PluginError):
    """Why the service of a provider did not answer.

    Servo tries again after a `status` that can pass, such as 429 or 503, and without any. With
    `code="context_length_exceeded"` it shortens the conversation.
    """

    def __init__(
        self,
        message: str,
        *,
        status: Optional[int] = None,
        retry_after: Optional[int] = None,
        code: Optional[str] = None,
    ) -> None:
        super().__init__(message)
        self.status = status
        self.retry_after = retry_after
        self.code = code


# ---------------------------------------------------------------------------------------------
# What a plugin adds


@dataclass
class ToolContext:
    """What a function gets in a parameter that is called `context`."""

    session: "Session"
    #: Set when the call is stopped, for functions that are not `async`. Those are canceled.
    stopped: threading.Event


@dataclass
class HookContext(ToolContext):
    #: Whether it is about an agent that the session started.
    subagent: bool = False


@dataclass
class CommandContext(ToolContext):
    ui: "CommandUi"


@dataclass
class CanvasContext(ToolContext):
    #: The canvas that it is about.
    canvas: "OpenCanvas"


@dataclass
class Refuse:
    """The answer of a hook that lets nothing through, with the reason for the model."""

    reason: str


@dataclass
class Change:
    """The answer of a hook that puts `text` in the place of the line, or of what it printed."""

    text: str


@dataclass
class ToolCall:
    """A line of the shell that is about to run."""

    line: str
    about: Optional[str] = None


@dataclass
class ToolResult:
    """What a line of the shell printed."""

    line: str
    text: str
    exit_code: Optional[int] = None


@dataclass
class ModelRequest:
    model: str
    messages: int


@dataclass
class Hooks:
    """Each gets what happens and the context, and returns `None` to let it through."""

    #: Before a line of the shell runs. When this raises, the line does not run.
    tool_before: Optional[Callable[..., Any]] = None
    #: Before the model reads what a line printed. When this raises, the model reads none of it.
    tool_after: Optional[Callable[..., Any]] = None
    #: Before each request to the model.
    model_before: Optional[Callable[..., Any]] = None


@dataclass
class Tool:
    name: str
    about: str
    run: Optional["_Function"]
    input: Mapping[str, Any]
    reads: bool = False
    asks: bool = False
    tools: Sequence["Tool"] = ()

    def _offered(self) -> Dict[str, Any]:
        offered = {
            "name": self.name,
            "about": self.about,
            "input": self.input,
            "reads": self.reads,
            "asks": self.asks,
        }
        if self.tools:
            offered["subtools"] = [_as_tool(one)._offered() for one in self.tools]
        return offered


def tool(
    function: Optional[Callable[..., Any]] = None,
    *,
    name: Optional[str] = None,
    about: Optional[str] = None,
    input: Optional[Mapping[str, Any]] = None,
    reads: bool = False,
    asks: bool = False,
    tools: Sequence[Any] = (),
) -> Any:
    """Make a function a command in the model's shell.

    Its parameters are the flags, by their types, and its docstring says what it is for: one line
    for the list of commands, and the rest for `--help`. What it returns is what the model reads.
    Anything but a string is written as JSON.

    - `input` is the JSON Schema of the flags, when the types do not say enough.
    - `reads`: it changes nothing, so nobody is asked about it.
    - `asks`: ask the person before each call, whatever the permissions say.
    - `tools` are subcommands. A tool with any takes nothing itself.
    """

    def make(function: Callable[..., Any]) -> Callable[..., Any]:
        called = name or function.__name__.replace("_", "-")
        run = None if tools else _Function(function, called, input)
        function.__servo_tool__ = Tool(  # type: ignore[attr-defined]
            name=called,
            about=_about(function, about),
            run=run,
            input=run.input if run else {},
            reads=reads,
            asks=asks,
            tools=tools,
        )
        return function

    return make if function is None else make(function)


@dataclass
class _Command:
    name: str
    about: str
    usage: Optional[str]
    run: Callable[..., Any]


def command(
    function: Optional[Callable[..., Any]] = None,
    *,
    name: Optional[str] = None,
    about: Optional[str] = None,
    usage: Optional[str] = None,
) -> Any:
    """Make a function a slash command.

    It gets what was typed after the name, and a `context` when it has such a parameter. A string
    that it returns is printed. `usage` is the arguments that it takes, such as `[branch]`.
    """

    def make(function: Callable[..., Any]) -> Callable[..., Any]:
        called = name or function.__name__.replace("_", "-")
        function.__servo_command__ = _Command(  # type: ignore[attr-defined]
            called, _about(function, about), usage, function
        )
        return function

    return make if function is None else make(function)


@dataclass
class _Action:
    name: str
    about: str
    run: "_Function"
    reads: bool


def action(
    function: Optional[Callable[..., Any]] = None,
    *,
    name: Optional[str] = None,
    about: Optional[str] = None,
    input: Optional[Mapping[str, Any]] = None,
    reads: bool = False,
) -> Any:
    """Make a function an action of a canvas.

    The page runs it with `servo.call`, and the model with `canvas do`. `reads`: it changes
    nothing, so the person is not asked when the model uses it.
    """

    def make(function: Callable[..., Any]) -> Callable[..., Any]:
        called = name or function.__name__.replace("_", "-")
        function.__servo_action__ = _Action(  # type: ignore[attr-defined]
            called, _about(function, about), _Function(function, called, input), reads
        )
        return function

    return make if function is None else make(function)


@dataclass
class CanvasAddress:
    """Where a server of the plugin has the page of a canvas."""

    #: It starts with `http://127.0.0.1:` or `http://localhost:`.
    url: str
    #: What the tab says from now on.
    title: Optional[str] = None


@dataclass
class Canvas:
    """A page beside the conversation, in the Servo app and the web interface.

    - `page` is a folder with an `index.html`, or an HTML file, in the folder of the plugin. Leave
      it out when the plugin has a server of its own for the page.
    - `open` gets what the canvas is opened with in its parameters. With a `page`, what it returns
      is `servo.data` there. Without one, it returns a `CanvasAddress`.
    - `close` runs when its tab was closed.
    - `actions` are functions with `@action`.
    """

    #: Lower-case letters, digits, and hyphens.
    name: str
    #: One line on what it is for, for the person and the model.
    about: str
    title: Optional[str] = None
    page: Optional[str] = None
    open: Optional[Callable[..., Any]] = None
    close: Optional[Callable[..., Any]] = None
    actions: Sequence[Callable[..., Any]] = ()
    #: The JSON Schema of what it can be opened with, when the types of `open` do not say enough.
    input: Optional[Mapping[str, Any]] = None
    #: The icon of its tab, by its name in https://lucide.dev/icons, such as `rocket`. The app has
    #: some three hundred of them, and its usual one for any other name.
    icon: Optional[str] = None
    _open: Optional["_Function"] = field(default=None, init=False, repr=False)
    _actions: Dict[str, _Action] = field(default_factory=dict, init=False, repr=False)

    def __post_init__(self) -> None:
        if self.open:
            self._open = _Function(self.open, self.name, self.input)
        for one in self.actions:
            made = getattr(one, "__servo_action__", None)
            if made is None:
                raise TypeError(f"{self.name}: each of its actions needs @action")
            self._actions[made.name] = made

    def _offered(self) -> Dict[str, Any]:
        offered: Dict[str, Any] = {
            "name": self.name,
            "title": self.title or self.name,
            "about": self.about,
            "input": self._open.input if self._open else dict(self.input or {}),
            "actions": [
                {"name": one.name, "about": one.about, "input": one.run.input, "reads": one.reads}
                for one in self._actions.values()
            ],
        }
        if self.page:
            offered["page"] = self.page
        if self.icon:
            offered["icon"] = self.icon
        return offered


def _about(function: Callable[..., Any], about: Optional[str]) -> str:
    about = about or inspect.getdoc(function)
    if not about:
        raise TypeError(f"{function.__name__} needs a docstring that says what it is for")
    return about


def _as_tool(made: Any) -> Tool:
    found = getattr(made, "__servo_tool__", made)
    if not isinstance(found, Tool):
        raise TypeError(f"{made!r} is no tool: it needs @tool")
    return found


# ---------------------------------------------------------------------------------------------
# Functions, and the JSON Schema of their parameters


class _Function:
    """A function that is called with the properties of an object."""

    def __init__(
        self, function: Callable[..., Any], name: str, schema: Optional[Mapping[str, Any]]
    ) -> None:
        self.function = function
        self.takes = list(inspect.signature(function).parameters.values())
        self.input = dict(schema) if schema is not None else self._derived(name)

    def _derived(self, name: str) -> Dict[str, Any]:
        hints = typing.get_type_hints(self.function, include_extras=True)
        properties: Dict[str, Any] = {}
        required = []
        for one in self.takes:
            if one.name == "context":
                continue
            if one.kind in (one.VAR_POSITIONAL, one.VAR_KEYWORD, one.POSITIONAL_ONLY):
                raise TypeError(f"{name}: the parameter {one.name} has no name to give it by")
            if one.name not in hints:
                raise TypeError(f"{name}: the parameter {one.name} needs a type")
            try:
                made = _schema_of(hints[one.name])
            except TypeError as error:
                raise TypeError(f"{name}: the parameter {one.name}: {error}") from None
            if one.default is one.empty:
                required.append(one.name)
            elif one.default is not None:
                made.setdefault("default", one.default)
            properties[one.name] = made
        if not properties:
            return {}
        schema: Dict[str, Any] = {"type": "object", "properties": properties}
        if required:
            schema["required"] = required
        return schema

    async def call(self, arguments: Any, context: ToolContext) -> Any:
        arguments = arguments if isinstance(arguments, dict) else {}
        takes_all = any(one.kind == one.VAR_KEYWORD for one in self.takes)
        names = {one.name for one in self.takes}
        given = {
            name: value for name, value in arguments.items() if takes_all or name in names
        }
        given.pop("context", None)
        if "context" in names:
            given["context"] = context
        return await _run(functools.partial(self.function, **given), context)


_PLAIN = {str: "string", int: "integer", float: "number", bool: "boolean"}
_UNIONS = (Union, type(int | str)) if sys.version_info >= (3, 10) else (Union,)


def _schema_of(hint: Any) -> Dict[str, Any]:
    if hint in _PLAIN:
        return {"type": _PLAIN[hint]}
    if hint is Any:
        return {}
    if hint in (dict, Dict):
        return {"type": "object"}
    if hint in (list, List):
        return {"type": "array"}
    of, inside = typing.get_origin(hint), typing.get_args(hint)
    if hasattr(hint, "__metadata__"):
        described = _schema_of(inside[0])
        said = [one for one in hint.__metadata__ if isinstance(one, str)]
        if said:
            described["description"] = said[0]
        return described
    if of is Literal:
        kinds = {type(one) for one in inside}
        made: Dict[str, Any] = {"enum": list(inside)}
        if len(kinds) == 1 and next(iter(kinds)) in _PLAIN:
            made["type"] = _PLAIN[next(iter(kinds))]
        return made
    if of in _UNIONS:
        rest = [one for one in inside if one is not type(None)]
        if len(rest) == 1:
            return _schema_of(rest[0])
    if of is list:
        return {"type": "array", "items": _schema_of(inside[0])}
    if of is dict:
        return {"type": "object", "additionalProperties": _schema_of(inside[1])}
    raise TypeError(f"no schema follows from {hint!r}, so pass one with input=")


async def _run(called: "functools.partial[Any]", context: ToolContext) -> Any:
    """Call a function, in a thread of its own when it is not `async`."""
    target = called.func
    if not inspect.isroutine(target):
        target = getattr(target, "__call__", target)
    if inspect.iscoroutinefunction(target):
        return await called()
    try:
        said = await asyncio.to_thread(called)
    except asyncio.CancelledError:
        context.stopped.set()
        raise
    return await said if inspect.isawaitable(said) else said


async def _run_with(function: Callable[..., Any], first: Any, context: ToolContext) -> Any:
    """Call `function` with `first`, and with the context when it takes one."""
    takes = inspect.signature(function).parameters
    if "context" in takes:
        return await _run(functools.partial(function, first, context=context), context)
    given = (first, context) if len(takes) > 1 else (first,)
    return await _run(functools.partial(function, *given), context)


# ---------------------------------------------------------------------------------------------
# The connection


class _Connection:
    def __init__(self) -> None:
        self.loop = asyncio.get_running_loop()
        # Standard output carries the messages, so what the plugin and its programs print goes to
        # standard error, and neither reads what Servo says.
        sys.stdout.flush()
        self.writes = os.fdopen(os.dup(1), "wb")
        self.reads = os.fdopen(os.dup(0), "rb")
        os.dup2(2, 1)
        sys.stdout = sys.stderr
        nothing = os.open(os.devnull, os.O_RDONLY)
        os.dup2(nothing, 0)
        os.close(nothing)
        self.writing = threading.Lock()
        self.waiting: Dict[int, "asyncio.Future[Any]"] = {}
        self.last = 0
        self.take: Callable[[Dict[str, Any]], None] = lambda message: None
        self.ended: Callable[[], None] = lambda: None

    def start(self) -> None:
        threading.Thread(target=self._read, name="servo", daemon=True).start()

    def _read(self) -> None:
        # Bytes end a line at a line feed and nothing else, as JSON may hold U+2028.
        for line in self.reads:
            if line.strip():
                self.loop.call_soon_threadsafe(self._heard, json.loads(line))
        try:
            self.loop.call_soon_threadsafe(self.ended)
        except RuntimeError:
            return  # The plugin is done itself.

    def _heard(self, message: Dict[str, Any]) -> None:
        if "method" in message:
            return self.take(message)
        asked = self.waiting.pop(message.get("id", 0), None)
        if asked is None or asked.done():
            return
        if "error" in message:
            asked.set_exception(PluginError(message["error"]["message"]))
        else:
            asked.set_result(message.get("result"))

    def send(self, message: Dict[str, Any]) -> None:
        text = json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False, default=_plain)
        # Half of a surrogate pair is no text.
        line = text.encode("utf-8", "replace") + b"\n"
        try:
            with self.writing:
                self.writes.write(line)
                self.writes.flush()
        except BrokenPipeError:
            pass  # Servo ended, and the reading side says so.

    async def ask(self, method: str, **params: Any) -> Any:
        self.last += 1
        number = self.last
        answer = self.waiting[number] = self.loop.create_future()
        given = {name: value for name, value in params.items() if value is not None}
        self.send({"id": number, "method": method, "params": given})
        try:
            return await answer
        finally:
            self.waiting.pop(number, None)


# ---------------------------------------------------------------------------------------------
# The session


@dataclass
class Message:
    id: str
    #: `user`, `assistant`, or `outside` for text that came from somewhere else.
    role: str
    text: str


@dataclass
class Context:
    """The conversation."""

    messages: List[Message]
    #: The tokens of the last request.
    tokens: Optional[int] = None
    #: The most that the model takes.
    limit: Optional[int] = None


@dataclass
class ModelAnswer:
    text: str
    #: Whether `text` is the whole answer.
    complete: bool
    model: str
    #: In millionths of a US dollar, when that is known.
    cost_micros: Optional[int] = None


@dataclass
class Ran:
    """A line that ran in the sandbox."""

    #: Absent for one that was stopped.
    exit_code: Optional[int] = None
    stdout: str = ""
    stderr: str = ""
    #: Whether it printed more than what is here.
    cut: bool = False
    #: Why it was stopped, or why it did not run.
    problem: Optional[str] = None


@dataclass
class AgentEnded:
    state: str
    answer: Optional[str] = None


class _Part:
    def __init__(self, connection: _Connection) -> None:
        self._connection = connection

    async def _ask(self, method: str, **params: Any) -> Any:
        return await self._connection.ask(method, **params)


class Ui(_Part):
    """Ways to ask the person. An answer is `None` when there is none."""

    async def ask(self, question: str) -> Optional[str]:
        return (await self._ask("ui.ask", question=question)).get("text")

    async def confirm(self, question: str) -> bool:
        return await self.choose(question, ["Yes", "No"]) == "Yes"

    async def choose(self, question: str, choices: Sequence[str]) -> Optional[str]:
        said = await self._ask("ui.ask", question=question, choices=list(choices))
        return next(iter(said.get("choices", ())), None)

    async def choose_several(self, question: str, choices: Sequence[str]) -> List[str]:
        said = await self._ask(
            "ui.ask", question=question, choices=list(choices), multiple=True
        )
        return list(said.get("choices", ()))


class CommandUi(Ui):
    """What a slash command can also do, where it was typed."""

    def __init__(self, connection: _Connection, call: int) -> None:
        super().__init__(connection)
        self._call = call

    async def print(self, text: str) -> None:
        """Print Markdown below the command."""
        await self._ask("ui.print", call=self._call, text=text)

    async def fill(self, text: str) -> None:
        """Put text into the message field."""
        await self._ask("ui.fill", call=self._call, text=text)

    async def pick(self, title: str, items: Sequence[Union[str, Mapping[str, str]]]) -> Any:
        """Have the person choose one of a list. Each is a text, or has `label` and `detail`."""
        rows = [{"label": one} if isinstance(one, str) else one for one in items]
        rows = [{key: row[key] for key in ("label", "detail") if row.get(key)} for row in rows]
        said = await self._ask("ui.pick", call=self._call, title=title, items=rows)
        index = said.get("index")
        return None if index is None else items[index]

    async def page(self, title: str, text: str) -> None:
        """Show a page of text until the person closes it."""
        await self._ask("ui.page", call=self._call, title=title, text=text)


class _Status(_Part):
    async def set(self, text: Optional[str] = None) -> None:
        """Show this beside the message field, or nothing."""
        await self._ask("status.set", text=text)


class _Models(_Part):
    async def ask(
        self,
        input: str,
        *,
        instructions: str = "",
        schema: Optional[Mapping[str, Any]] = None,
        model: Optional[str] = None,
        max_output_tokens: Optional[int] = None,
    ) -> ModelAnswer:
        """Ask a model beside the conversation. Without `model`, it is a small one."""
        said = await self._ask(
            "models.ask",
            input=input,
            instructions=instructions,
            schema=schema,
            model=model,
            max_output_tokens=max_output_tokens,
        )
        return _made(ModelAnswer, said)


class _Shell(_Part):
    async def run(
        self,
        line: str,
        *,
        about: str = "",
        timeout: Optional[int] = None,
        input: Optional[str] = None,
    ) -> Ran:
        """Run a line of `bash` in the sandbox of the session, under its permissions.

        Servo's own commands, such as `memory` and `agent`, are there too.

        The person reads `about` when they are asked. `timeout` is in seconds.
        """
        said = await self._ask(
            "shell.run", line=line, about=about, timeout_s=timeout, input=input
        )
        return _made(Ran, said)


class Agent(_Part):
    """An agent that the plugin started."""

    def __init__(self, connection: _Connection, id: str) -> None:
        super().__init__(connection)
        self.id = id

    async def wait(self) -> AgentEnded:
        return _made(AgentEnded, await self._ask("agents.wait", id=self.id))

    async def send(self, text: str) -> None:
        await self._ask("agents.send", id=self.id, text=text)

    async def stop(self) -> None:
        await self._ask("agents.stop", id=self.id)


class _Agents(_Part):
    async def start(
        self,
        task: str,
        *,
        label: Optional[str] = None,
        model: Optional[str] = None,
        instructions: Optional[str] = None,
        read_only: bool = False,
    ) -> Agent:
        """Start an agent, and go on while it works."""
        said = await self._ask(
            "agents.start",
            task=task,
            label=label,
            model=model,
            instructions=instructions,
            read_only=read_only,
        )
        return Agent(self._connection, said["id"])


class _Canvases(_Part):
    async def open(self, name: str, input: Any = None) -> None:
        await self._ask("canvas.open", name=name, input=input)

    async def update(self, name: str, data: Any) -> None:
        """Give the page of a canvas that is open other data."""
        # No data is data too, and `ask` leaves `None` out.
        await self._ask("canvas.update", name=name, data=data)

    async def close(self, name: str) -> None:
        await self._ask("canvas.close", name=name)


class OpenCanvas(_Part):
    """The canvas that a function of it is about."""

    def __init__(self, connection: _Connection, name: str) -> None:
        super().__init__(connection)
        self.name = name

    async def update(self, data: Any) -> None:
        """Give the page other data."""
        await self._ask("canvas.update", name=self.name, data=data)

    async def close(self) -> None:
        await self._ask("canvas.close", name=self.name)


class _Scope(_Part):
    def __init__(self, connection: _Connection, scope: str) -> None:
        super().__init__(connection)
        self._scope = scope

    async def get(self, key: str, default: Any = None) -> Any:
        said = await self._ask("store.get", scope=self._scope, key=key)
        return said.get("value", default)

    async def set(self, key: str, value: Any) -> None:
        """Keep `value`, which JSON can hold. `None` is the same as `delete`."""
        await self._ask("store.set", scope=self._scope, key=key, value=value)

    async def delete(self, key: str) -> None:
        await self._ask("store.set", scope=self._scope, key=key)


class _Store:
    """What the plugin keeps: for the session, its project, or all sessions of the person."""

    def __init__(self, connection: _Connection) -> None:
        self.session = _Scope(connection, "session")
        self.project = _Scope(connection, "project")
        self.user = _Scope(connection, "user")


EventName = Literal["turn.started", "turn.ended", "message", "session.ended"]


class Session(_Part):
    """The session that the plugin is in."""

    def __init__(self, connection: _Connection) -> None:
        super().__init__(connection)
        self.id = ""
        #: The folder that the session works in.
        self.cwd = os.getcwd()
        #: The model at the start, as `provider/model`.
        self.model: Optional[str] = None
        #: The version of Servo.
        self.servo = ""
        self.ui = Ui(connection)
        self.status = _Status(connection)
        self.models = _Models(connection)
        self.shell = _Shell(connection)
        self.agents = _Agents(connection)
        self.canvas = _Canvases(connection)
        self.store = _Store(connection)
        self._closed = asyncio.Event()
        self._listeners: Dict[str, List[Callable[..., Any]]] = {}

    async def closed(self) -> None:
        """Wait until the session ends. A plugin that ends before is missing in it."""
        await self._closed.wait()

    async def send(self, text: str, *, cause: str = "") -> None:
        """Start a turn with this message. `cause` says what it is about, for the person."""
        await self._ask("session.send", text=text, cause=cause)

    async def tell(self, text: str) -> None:
        """Have the model read this with the next request, without a turn of its own."""
        await self._ask("session.tell", text=text)

    async def context(self) -> Context:
        """Read the conversation."""
        said = await self._ask("session.context")
        made = _made(Context, said)
        made.messages = [_made(Message, one) for one in said.get("messages", ())]
        return made

    async def drop_messages(self, ids: Sequence[str]) -> None:
        """Leave the messages with these ids out of what the model reads from now on."""
        await self._ask("session.context.edit", op="drop", messages=list(ids))

    async def summarize_messages(self, ids: Sequence[str], text: str) -> None:
        """Have the model read `text` in place of the messages with these ids."""
        await self._ask(
            "session.context.edit", op="summarize", messages=list(ids), text=text
        )

    async def pin_messages(self, ids: Sequence[str]) -> None:
        """Keep the messages with these ids from being dropped or summarized."""
        await self._ask("session.context.edit", op="pin", messages=list(ids))

    async def unpin_messages(self, ids: Sequence[str]) -> None:
        await self._ask("session.context.edit", op="unpin", messages=list(ids))

    async def rename(self, title: str) -> None:
        await self._ask("session.rename", title=title)

    async def log(self, message: str, *, hint: Optional[str] = None) -> None:
        """Keep a line in the session for the person. With `hint`, it is a warning."""
        await self._ask("session.log", message=message, hint=hint)

    def on(self, event: EventName, listener: Callable[..., Any]) -> Callable[[], None]:
        """Call `listener` with the details, as a dictionary, each time this happens.

        Call what it returns to stop that.
        """
        every = self._listeners.setdefault(event, [])
        every.append(listener)
        return lambda: every.remove(listener) if listener in every else None


def _made(kind: Any, said: Mapping[str, Any]) -> Any:
    """One of `kind` from what Servo said, without what this SDK does not know."""
    known = kind.__dataclass_fields__
    return kind(**{name: value for name, value in said.items() if name in known})


# ---------------------------------------------------------------------------------------------
# Providers


@dataclass
class ProviderAt:
    """Where a provider is, from the config of whoever uses it."""

    base_url: Optional[str] = None
    api_key: Optional[str] = None
    headers: Dict[str, str] = field(default_factory=dict)


@dataclass
class ProviderRequest:
    """The conversation so far, as the model is to read it.

    A message is a dictionary with a `role` (`user`, `assistant`, or `tool`), its `parts`, and for
    the result of a call the `call` with its id, and `failed`. A part is `{"type": "text", "text"}`,
    `{"type": "thinking", "text"}`, `{"type": "call", "id", "name", "arguments"}`, or
    `{"type": "file", "media_type", "name", "data"}` with `data` in base64. A tool has a `name`, an
    `about`, and its `input` as a JSON Schema.
    """

    model: str
    system: str
    messages: List[Dict[str, Any]]
    tools: List[Dict[str, Any]]
    effort: Optional[str] = None
    max_output_tokens: Optional[int] = None
    #: The JSON Schema of the answer, when it has to be JSON.
    schema: Optional[Dict[str, Any]] = None
    #: What else the config sets for the request.
    settings: Dict[str, Any] = field(default_factory=dict)


@dataclass
class ProviderModel:
    id: str
    name: Optional[str] = None
    #: In tokens.
    context_window: Optional[int] = None
    max_output_tokens: Optional[int] = None
    #: How much it can be asked to think. An empty list says that it cannot be.
    efforts: Optional[List[str]] = None
    #: Whether it reads images.
    images: Optional[bool] = None


@dataclass
class Provider:
    """What answers for the providers whose `api` in the config is this one.

    - `ask` gets a `ProviderRequest` and a `ProviderAt`, and yields the answer in pieces: parts
      like those of a message, `{"type": "usage", "input", "output"}`, and
      `{"type": "end", "reason"}` with `length` or `refused` when it is not done. What a part has
      as `keep` comes back with it in later requests.
    - With `speaks`, a format of Servo's such as `chat_completions`, Servo sends the requests.
      `connect` then gets a `ProviderAt` and returns another with what to change, such as a header.
    - `models` gets a `ProviderAt` and returns ids, or a `ProviderModel` for each.

    Each can be a plain function, which runs in a thread, or an asynchronous one.
    """

    api: str
    ask: Optional[Callable[..., Any]] = None
    speaks: Optional[str] = None
    connect: Optional[Callable[..., Any]] = None
    models: Optional[Callable[..., Any]] = None


# ---------------------------------------------------------------------------------------------
# Sandboxes


@dataclass
class SandboxAt:
    """What the commands in a sandbox work with.

    Every path is one on this computer, and the commands look for it at the same place.
    """

    #: The folder that commands start in.
    workspace: str
    #: The folder for their temporary files.
    temp: str
    #: Everything they need, as `{"path", "writes"}`, where `writes` says whether they change it.
    paths: List[Dict[str, Any]]
    #: What no command is to read, from `sandbox.read_deny` in the config.
    closed: List[str]
    #: `open`, `allowlist`, or `off`, from `sandbox.network` in the config.
    network: str
    #: The hosts that `allowlist` lets commands reach.
    hosts: List[str]


@dataclass
class OpenSandbox:
    """A sandbox that is ready.

    - `command` is the program that brings a command into it, with its arguments. Servo puts the
      command after them. `{cwd}` becomes the folder that the command runs in, and the word
      `{env}` becomes `--env` and a name for each of its variables. Without `{env}`, the program is
      given the variables itself.
    - `without` are the variables that stay out, such as `HOME`, and `variables` are some for the
      program only, such as `DOCKER_HOST`.
    - `stop` gets a run and `INT`, `TERM`, or `KILL`, and ends that command with everything it
      started. Each of its processes has the run as the variable `SERVO_RUN`.
    - `close` takes the sandbox down.
    """

    command: Sequence[str]
    without: Sequence[str] = ()
    variables: Mapping[str, str] = field(default_factory=dict)
    stop: Optional[Callable[[str, str], Any]] = None
    close: Optional[Callable[[], Any]] = None


@dataclass
class Sandbox:
    """Where commands run when `sandbox.mode` in the config is this `mode`, such as a container.

    `open` gets a `SandboxAt` before the first command of a session or of an agent, and returns an
    `OpenSandbox`. It can be a plain function, which runs in a thread, or an asynchronous one.
    """

    mode: str
    #: One line on where commands run, for the owner and the model.
    about: str
    open: Callable[[SandboxAt], Any]


async def _pieces(answer: Any) -> Any:
    if hasattr(answer, "__aiter__"):
        async for piece in answer:
            yield piece
        return
    pieces, over = iter(answer), object()
    while True:
        piece = await asyncio.to_thread(next, pieces, over)
        if piece is over:
            return
        yield piece


# ---------------------------------------------------------------------------------------------
# The plugin


class _Plugin:
    def __init__(
        self,
        connection: _Connection,
        session: Session,
        tools: Sequence[Any],
        hooks: Hooks,
        commands: Sequence[Any],
        canvases: Sequence[Canvas],
        providers: Sequence[Provider] = (),
        sandboxes: Sequence[Sandbox] = (),
    ) -> None:
        self.connection = connection
        self.session = session
        self.tools = {one.name: one for one in map(_as_tool, tools)}
        self.hooks = hooks
        self.commands: Dict[str, _Command] = {}
        for one in commands:
            made = getattr(one, "__servo_command__", None)
            if made is None:
                raise TypeError(f"{one!r} is no slash command: it needs @command")
            self.commands[made.name] = made
        self.canvases = {one.name: one for one in canvases}
        self.providers = {one.api: one for one in providers}
        self.sandboxes = {one.mode: one for one in sandboxes}
        self.inside: Dict[int, OpenSandbox] = {}
        self.opening: Set["asyncio.Future[Any]"] = set()
        #: What takes sandboxes down, which the end of the session waits for.
        self.closing: Set["asyncio.Task[None]"] = set()
        # What comes before the plugin has its session waits until the code after
        # `await join_session` ran, which is where it makes what its tools use.
        self.held: Optional[List[Dict[str, Any]]] = []
        self.running: Dict[int, "asyncio.Task[None]"] = {}
        self.tasks: "set[asyncio.Task[None]]" = set()

    def take(self, message: Dict[str, Any]) -> None:
        method, params = message["method"], message.get("params") or {}
        if method == "cancel":
            call = params.get("call")
            running = self.running.get(call) if call is not None else None
            if running:
                running.cancel()
            elif self.held:
                self.held = [one for one in self.held if _call_of(one) != call]
        # A list of models or a place for a command can be wanted before there is a session.
        elif self.held is not None and not method.startswith(("provider.", "sandbox.")):
            self.held.append(message)
        elif method == "event":
            self._happened(dict(params))
        else:
            self._answer(message.get("id"), method, params)

    def begin(self) -> None:
        before, self.held = self.held or [], None
        for message in before:
            self.take(message)

    def _keep(self, work: Any, kept: Any = None) -> "asyncio.Task[None]":
        task = self.connection.loop.create_task(work)
        kept = self.tasks if kept is None else kept
        kept.add(task)
        task.add_done_callback(kept.discard)
        return task

    def _answer(self, number: Any, method: str, params: Dict[str, Any]) -> None:
        async def answer() -> None:
            try:
                run = self._METHODS.get(method)
                if run is None:
                    raise PluginError(f"the plugin has no {method}")
                result = await run(self, params)
                if number is not None:
                    self.connection.send({"id": number, "result": result})
            except asyncio.CancelledError:
                self._failed(number, "it was stopped")
                raise
            except Exception as error:
                if number is None:
                    # Servo does not wait for it.
                    await self.session.log(f"{method}: {_shown(error)}")
                else:
                    self._failed(number, _shown(error))

        task = self._keep(answer(), self.closing if method == "sandbox.close" else None)
        # Slash commands have numbers of their own, and are not canceled.
        call = None if method == "command.run" else params.get("call")
        if call is not None:
            self.running[call] = task
            task.add_done_callback(lambda _: self.running.pop(call, None))

    def _failed(self, number: Any, why: str) -> None:
        self.connection.send({"id": number, "error": {"code": -32000, "message": why}})

    def _happened(self, params: Dict[str, Any]) -> None:
        event = params.pop("event", "")

        async def tell(listener: Callable[..., Any]) -> None:
            # A fault in one is not the end of the plugin.
            try:
                await _run(functools.partial(listener, params), self._context())
            except Exception as error:
                await self.session.log(f"{event}: {_shown(error)}")

        for listener in list(self.session._listeners.get(event, ())):
            self._keep(tell(listener))

    def _context(self) -> ToolContext:
        return ToolContext(self.session, threading.Event())

    async def _tool(self, params: Dict[str, Any]) -> Dict[str, Any]:
        found = self.tools[params["command"]]
        below = params.get("subcommand")
        if below is not None:
            found = next(one for one in map(_as_tool, found.tools) if one.name == below)
        try:
            if found.run is None:
                raise PluginError(f"{found.name} needs a subcommand")
            said = await found.run.call(params.get("arguments"), self._context())
            return {"text": _text(said)}
        except Exception as error:
            return {"text": _shown(error), "is_error": True}

    async def _hook(self, params: Dict[str, Any]) -> Dict[str, Any]:
        at = dict(params["at"])
        point = at.pop("point")
        kinds = {"tool_before": ToolCall, "tool_after": ToolResult, "model_before": ModelRequest}
        hook = getattr(self.hooks, point, None) if point in kinds else None
        if hook is None:
            raise PluginError(f"there is no hook {point}")
        context = HookContext(self.session, threading.Event(), params.get("subagent", False))
        said = await _run_with(hook, _made(kinds[point], at), context)
        if said is None:
            return {"answer": "continue"}
        if isinstance(said, Refuse) and point != "tool_after":
            return {"answer": "refuse", "reason": said.reason}
        if isinstance(said, Change) and point != "model_before":
            return {"answer": "change", "text": said.text}
        # It wanted something, and going on as if it had not could let through what it guards.
        raise PluginError(f"{point} cannot answer with {said!r}")

    async def _command(self, params: Dict[str, Any]) -> Dict[str, Any]:
        ui = CommandUi(self.connection, params["call"])
        context = CommandContext(self.session, threading.Event(), ui)
        run = self.commands[params["name"]].run
        said = await _run_with(run, params.get("args", ""), context)
        if isinstance(said, str):
            await ui.print(said)
        return {}

    def _canvas(self, name: str) -> CanvasContext:
        about = OpenCanvas(self.connection, name)
        return CanvasContext(self.session, threading.Event(), about)

    async def _open(self, params: Dict[str, Any]) -> Dict[str, Any]:
        canvas = self.canvases[params["name"]]
        context = self._canvas(canvas.name)
        said = await canvas._open.call(params.get("input"), context) if canvas._open else None
        if canvas.page:
            return {"result": said}
        if not isinstance(said, CanvasAddress):
            raise PluginError(
                f"{canvas.name} has no page, so its open has to return a CanvasAddress"
            )
        answer = {"address": said.url}
        if said.title is not None:
            answer["title"] = said.title
        return answer

    async def _act(self, params: Dict[str, Any]) -> Dict[str, Any]:
        canvas = self.canvases[params["name"]]
        run = canvas._actions[params["action"]].run
        return {"result": await run.call(params.get("input"), self._canvas(canvas.name))}

    async def _close(self, params: Dict[str, Any]) -> Dict[str, Any]:
        canvas = self.canvases[params["name"]]
        if canvas.close:
            context = self._canvas(canvas.name)
            given = [context] if inspect.signature(canvas.close).parameters else []
            await _run(functools.partial(canvas.close, *given), context)
        return {}

    async def _ask_provider(self, params: Dict[str, Any]) -> Dict[str, Any]:
        provider = self.providers[params["api"]]
        answer: Dict[str, Any] = {}
        try:
            if provider.ask is None:
                raise PluginError(f"the provider {provider.api} has no ask")
            request = _made(ProviderRequest, params["request"])
            asked = provider.ask(request, _made(ProviderAt, params.get("at", {})))
            async for piece in _pieces(asked):
                kind = piece.get("type")
                if kind == "end":
                    answer["end"] = piece.get("reason", "done")
                elif kind == "usage":
                    answer["usage"] = {name: of for name, of in piece.items() if name != "type"}
                else:
                    told = {"call": params["call"], "part": piece}
                    self.connection.send({"method": "provider.part", "params": told})
        except ProviderError as error:
            answer["problem"] = {
                "message": str(error),
                "status": error.status,
                "retry_after_s": error.retry_after,
                "code": error.code,
            }
        except PluginError:
            raise
        except Exception as error:
            # Such as a connection that broke, which can pass.
            answer["problem"] = {"message": _shown(error)}
        return answer

    async def _connect_provider(self, params: Dict[str, Any]) -> Dict[str, Any]:
        provider = self.providers[params["api"]]
        if provider.connect is None:
            return {}
        at = _made(ProviderAt, params.get("at", {}))
        there = await _run(functools.partial(provider.connect, at), self._context())
        return asdict(there) if there else {}

    async def _provider_models(self, params: Dict[str, Any]) -> Dict[str, Any]:
        provider = self.providers[params["api"]]
        assert provider.models is not None
        at = _made(ProviderAt, params.get("at", {}))
        models = await _run(functools.partial(provider.models, at), self._context())
        made = (ProviderModel(one) if isinstance(one, str) else one for one in models)
        return {"models": [asdict(one) for one in made]}

    async def _open_sandbox(self, params: Dict[str, Any]) -> Dict[str, Any]:
        at = _made(SandboxAt, params["at"])
        opens = functools.partial(self.sandboxes[params["mode"]].open, at)
        opening = asyncio.ensure_future(_run(opens, self._context()))
        self.opening.add(opening)
        try:
            place = await asyncio.shield(opening)
        except asyncio.CancelledError:
            # Nobody waits for it any more, and it gets ready all the same.
            if opening in self.opening:
                self.opening.discard(opening)
                self._keep(self._drop(opening), self.closing)
            raise
        except Exception:
            self.opening.discard(opening)
            raise
        self.opening.discard(opening)
        self.inside[params["sandbox"]] = place
        return {
            "command": list(place.command),
            "without": list(place.without),
            "variables": dict(place.variables),
            "stops": place.stop is not None,
        }

    async def _drop(self, opening: "asyncio.Future[Any]") -> None:
        await self._take_down(await opening)

    async def _take_down(self, place: Optional[OpenSandbox]) -> None:
        if place is not None and place.close is not None:
            await _run(functools.partial(place.close), self._context())

    async def _stop_in_sandbox(self, params: Dict[str, Any]) -> Dict[str, Any]:
        place = self.inside.get(params["sandbox"])
        if place is not None and place.stop is not None:
            stop = functools.partial(place.stop, params["run"], params["signal"])
            await _run(stop, self._context())
        return {}

    async def _close_sandbox(self, params: Dict[str, Any]) -> Dict[str, Any]:
        await self._take_down(self.inside.pop(params["sandbox"], None))
        return {}

    async def close_all(self) -> None:
        """Take down every sandbox there is, and those that are still getting ready."""
        opening = list(self.opening)
        self.opening.clear()
        ready = await asyncio.gather(*opening, return_exceptions=True)
        places = [one for one in ready if isinstance(one, OpenSandbox)]
        places.extend(self.inside.values())
        self.inside.clear()
        down = map(self._take_down, places)
        await asyncio.gather(*down, *self.closing, return_exceptions=True)

    _METHODS: Dict[str, Callable[["_Plugin", Dict[str, Any]], Any]] = {
        "tool.run": _tool,
        "hook.run": _hook,
        "command.run": _command,
        "canvas.start": _open,
        "canvas.act": _act,
        "canvas.stop": _close,
        "provider.ask": _ask_provider,
        "provider.connect": _connect_provider,
        "provider.models": _provider_models,
        "sandbox.open": _open_sandbox,
        "sandbox.stop": _stop_in_sandbox,
        "sandbox.close": _close_sandbox,
    }


def _call_of(message: Mapping[str, Any]) -> Any:
    if message.get("method") == "command.run":
        return None
    return (message.get("params") or {}).get("call")


def _text(said: Any) -> str:
    if said is None:
        return ""
    if isinstance(said, str):
        return said
    return json.dumps(said, ensure_ascii=False, indent=2, default=_plain)


def _plain(value: Any) -> Any:
    """What JSON has for a value that it cannot hold."""
    if is_dataclass(value) and not isinstance(value, type):
        return asdict(value)
    raise TypeError(f"JSON cannot hold {value!r}")


def _shown(error: BaseException) -> str:
    return str(error) if isinstance(error, PluginError) else f"{type(error).__name__}: {error}"


_joined = False


async def join_session(
    *,
    about: str = "",
    tools: Sequence[Any] = (),
    hooks: Optional[Hooks] = None,
    commands: Sequence[Any] = (),
    canvases: Sequence[Canvas] = (),
    providers: Sequence[Provider] = (),
    sandboxes: Sequence[Sandbox] = (),
    prompt: Optional[str] = None,
) -> Session:
    """Add this plugin to the session that started the program.

    It returns once the session is open, so write to the session after it, and call it within 20
    seconds. Then wait for `session.closed()`.

    - `about` is one line on what the plugin is for.
    - `tools` are functions with `@tool`, and `commands` are functions with `@command`.
    - `prompt` is what the model reads about the plugin at the start of each session.
    """
    global _joined
    if _joined:
        raise PluginError("join_session can be called only once")
    if not os.environ.get("SERVO_PLUGIN_PROTOCOL"):
        raise PluginError("Servo starts a plugin itself: servo --plugin <folder>")
    _joined = True
    hooks = hooks or Hooks()
    connection = _Connection()
    session = Session(connection)
    plugin = _Plugin(connection, session, tools, hooks, commands, canvases, providers, sandboxes)

    def leave(seconds: float) -> None:
        # A thread that goes on would keep the program.
        last = threading.Timer(seconds, os._exit, [0])
        last.daemon = True
        last.start()

    async def over() -> None:
        await plugin.close_all()
        leave(2)
        session._closed.set()

    def ended() -> None:
        # Servo is done with it, and whatever it still does is not wanted.
        for task in list(plugin.tasks):
            task.cancel()
        for asked in connection.waiting.values():
            asked.cancel()
        leave(20)
        plugin._keep(over())

    connection.take = plugin.take
    connection.ended = ended
    connection.start()
    points = ("tool_before", "tool_after", "model_before")
    start = await connection.ask(
        "join",
        protocol=_PROTOCOL,
        about=about,
        tools=[one._offered() for one in plugin.tools.values()],
        hooks=[point for point in points if getattr(hooks, point)],
        commands=[
            {
                "name": one.name,
                "about": one.about,
                **({"usage": one.usage} if one.usage else {}),
            }
            for one in plugin.commands.values()
        ],
        canvases=[one._offered() for one in canvases],
        providers=[
            {
                "api": one.api,
                "lists": one.models is not None,
                **({"speaks": one.speaks} if one.speaks else {}),
            }
            for one in providers
        ],
        sandboxes=[{"mode": one.mode, "about": one.about} for one in sandboxes],
        prompt=prompt,
    )
    opened = start["session"]
    session.id, session.cwd = opened["id"], opened["cwd"]
    session.model, session.servo = opened.get("model"), start["servo"]
    connection.loop.call_soon(plugin.begin)
    return session
