from __future__ import annotations

import asyncio
import dataclasses
import os
import threading
import typing
import weakref
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from typing import (
    TYPE_CHECKING,
    Any,
    Literal,
    TypedDict,
    TypeVar,
)

from ._below import SKILL, describe_below
from ._built_in import JOB, BuiltIn, ContextFiles, Jobs, Mcp, Memory, Web
from ._errors import InvalidAgentError, RefusedError
from ._hooks import Hooks
from ._options import Limits, OnPermission, OnQuestion
from ._program import Program
from ._result import RunResult
from ._servo import find_servo, make_home
from ._session import Opening, RunStream, Session, With, _Live, stream_later
from ._shell import Path, Shell, list_of, user_home
from ._tool import Tool, is_tool, tool_of

if TYPE_CHECKING:
    from typing_extensions import Self, Unpack

T = TypeVar("T")

# The command that asks whoever the agent talks to.
_ASK_USER = "ask-user"

Permissions = Literal["all", "auto", "manual"]


class LoopChanges(TypedDict, total=False):
    """What another `AgentLoop` can have."""

    name: str
    model: str | None
    instructions: str
    tools: Sequence[object]
    agents: Sequence[Agent]
    hooks: Hooks | None
    shell: Shell | None
    permissions: Permissions | None
    limits: Limits | None
    on_permission: OnPermission | None
    api_key: str | None
    api_key_env: str | None
    home: Path | None
    servo: Path | None
    settings: Mapping[str, Any]


class AgentChanges(LoopChanges, total=False):
    """What another `Agent` can have."""

    about: str | None
    skills: Sequence[Path]
    on_question: OnQuestion | None


@dataclass(frozen=True)
class Options:
    """What an agent is made of."""

    name: str
    about: str | None = None
    model: str | None = None
    instructions: str = ""
    tools: Sequence[Tool | BuiltIn] = ()
    agents: Sequence[Agent] = ()
    skills: Sequence[str] = ()
    hooks: Hooks | None = None
    shell: Shell | None = None
    permissions: Permissions | None = None
    limits: Limits | None = None
    on_permission: OnPermission | None = None
    on_question: OnQuestion | None = None
    api_key: str | None = dataclasses.field(default=None, repr=False)
    api_key_env: str | None = None
    home: Path | None = None
    servo: Path | None = None
    settings: Mapping[str, Any] = dataclasses.field(default_factory=dict, repr=False)

    def but(self, more: Mapping[str, Any]) -> Options:
        """These with `more`, where lists are added to and the rest is replaced."""
        more = dict(more)
        if "tools" in more:
            more["tools"] = (*self.tools, *_tools_of(more["tools"]))
        if "agents" in more:
            more["agents"] = (*self.agents, *list_of(more["agents"], "agents"))
        if "skills" in more:
            folders = list_of(more["skills"], "skills")
            more["skills"] = [os.path.abspath(os.path.expanduser(one)) for one in folders]
        if "settings" in more:
            more["settings"] = {**self.settings, **(more["settings"] or {})}
        # One key takes the place of the other.
        if more.get("api_key") is not None:
            more.setdefault("api_key_env", None)
        if more.get("api_key_env") is not None:
            more.setdefault("api_key", None)
        return dataclasses.replace(self, **more)


def _tools_of(given: Sequence[object] | None) -> list[Tool | BuiltIn]:
    made: list[Tool | BuiltIn] = []
    for one in list_of(given, "tools"):
        if isinstance(one, (Memory, Jobs, Web, Mcp, ContextFiles)):
            made.append(one)
        elif is_tool(one):
            made.append(tool_of(one))
        else:
            raise InvalidAgentError(f"{one!r} is no tool: it needs @tool")
    return made


class _Running:
    """The `servo` that agents made from each other run their sessions in, once there is one."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pid = os.getpid()
        self._program: Program | None = None
        self._unused: weakref.finalize[[], _Running] | None = None

    async def program(self, options: Options) -> Program:
        """The `servo` that runs, or a new one."""
        if self._pid != os.getpid():
            # Another thread could have had it when this process was made.
            self._lock, self._pid = threading.Lock(), os.getpid()
        with self._lock:
            program = self._program
            if program is None or program.is_over:
                shell = options.shell
                # Without a sandbox its commands are those of whoever runs this.
                home = user_home() if shell is not None and shell._unsandboxed else None
                servo = find_servo(options.servo)
                program = Program(servo, make_home(options.home), home)
                self._is_of(program)
                # When nobody has its agents and sessions any more, it can end.
                self._unused = weakref.finalize(self, program.let_go)
                # It ends with this program anyway.
                self._unused.atexit = False  # type: ignore[misc]
        try:
            await program.greeted()
        except Exception:
            await self.end(program)
            raise
        return program

    def _is_of(self, program: Program | None) -> None:
        if self._unused is not None:
            self._unused.detach()
            self._unused = None
        self._program = program

    async def end(self, which: Program | None = None) -> None:
        """End the `servo`, or only when it is `which`, and wait until it is gone."""
        with self._lock:
            program = which or self._program
            if program is self._program:
                self._is_of(None)
        if program is not None:
            await asyncio.get_running_loop().run_in_executor(None, program.end)


class _Described:
    """An agent of either kind."""

    _options: Options
    _running: _Running

    def _made(self, name: str, given: Mapping[str, Any]) -> None:
        if not isinstance(name, str):
            raise InvalidAgentError(f"its name is a text, and not {name!r}")
        said = {key: value for key, value in given.items() if value is not None}
        both = "api_key" in said and "api_key_env" in said
        if both:
            raise InvalidAgentError(f"the agent {name} has both api_key and api_key_env")
        self._options = Options(name).but(said)
        self._running = _Running()

    def __repr__(self) -> str:
        return f"{type(self).__name__}({self._options.name!r})"

    def _clone(self, more: Mapping[str, Any]) -> Self:
        made = type(self).__new__(type(self))
        made._options = self._options.but(more)
        # These are of the program.
        is_other = any(one in more for one in ("home", "servo", "shell"))
        made._running = _Running() if is_other else self._running
        return made

    @typing.overload
    async def run(self, text: str, *, context: Any = None) -> RunResult[str]: ...
    @typing.overload
    async def run(self, text: str, *, output: type[T], context: Any = None) -> RunResult[T]: ...
    @typing.overload
    async def run(self, text: str, *, output: Any, context: Any = None) -> RunResult[Any]: ...
    async def run(self, text: str, *, output: Any = None, context: Any = None) -> RunResult[Any]:
        """Say `text` in a session of its own, and wait for the result. It raises an `AgentError`
        that says why when there is no answer. Canceling it interrupts the run.

        Args:
            text: What is said.
            output: What the answer looks like, as for `Session.run`.
            context: What the session is about for your program, such as who the user is. The tools,
                hooks, and handlers get it with each call, and the model does not see it.
        """
        return await stream_later(lambda: self._open(None, context), text, output).result()

    @typing.overload
    def run_sync(self, text: str, *, context: Any = None) -> RunResult[str]: ...
    @typing.overload
    def run_sync(self, text: str, *, output: type[T], context: Any = None) -> RunResult[T]: ...
    @typing.overload
    def run_sync(self, text: str, *, output: Any, context: Any = None) -> RunResult[Any]: ...
    def run_sync(self, text: str, *, output: Any = None, context: Any = None) -> RunResult[Any]:
        """The same as `run`, for a program that is not `async`. It cannot be called in one that
        is."""
        try:
            asyncio.get_running_loop()
        except RuntimeError:
            return asyncio.run(self.run(text, output=output, context=context))
        raise RuntimeError("an event loop runs here already, so use `await agent.run(...)`")

    def stream(self, text: str, *, context: Any = None) -> RunStream[str]:
        """The same as `run`, with what happens until the result is there."""
        return stream_later(lambda: self._open(None, context), text, None)

    def session(self, *, context: Any = None) -> Opening:
        """Begin a conversation, with `async with agent.session() as session:`. With `await` in the
        place of that you close it yourself. It raises an `AgentError` when the agent cannot be
        built, or there is no `servo` to run it.

        Args:
            context: What the session is about for your program, such as who the user is. The tools,
                hooks, and handlers get it with each call, and the model does not see it.
        """
        return Opening(lambda: self._open(None, context))

    def resume(self, id: str, *, context: Any = None) -> Opening:
        """Go on with the session `id`, which is in the `home` of this agent. It fails as `session`
        does, and when there is no such session."""
        return Opening(lambda: self._open(id, context))

    async def close(self) -> None:
        """End all sessions of this agent, and of those that were cloned from it, with the `servo`
        they run in. That happens by itself when your program ends, or has no use for the agent any
        more. Another run starts a new one. `async with agent:` does it too."""
        await self._running.end()

    async def __aenter__(self) -> Self:
        return self

    async def __aexit__(self, *_: object) -> None:
        await self.close()

    async def _open(self, id: str | None, context: Any) -> Session:
        options, agent = self._options, self._describe()
        workspace = agent["shell"]["workspace"]
        program = await self._running.program(options)
        started = {"chat": True} if workspace is None else {"cwd": workspace}
        which: dict[str, Any] = {"new": started} if id is None else {"id": id}
        opening = await program.open_session({**which, "agent": agent})
        opened = opening.get("opened")
        if not opened:
            raise _needs((opening.get("needs") or {}).get("kind"))
        below = (one for agent in options.agents for one in agent._options.tools)
        made = With(
            limits=options.limits or Limits(),
            tools=[one for one in (*options.tools, *below) if isinstance(one, Tool)],
            on_permission=options.on_permission,
            on_question=options.on_question,
            hooks=options.hooks or Hooks(),
            context=context,
        )
        live = await _Live.begin(program, opened, id is not None, made)
        # The session keeps its `servo` from ending.
        return Session(live, self._running)

    def _describe(self) -> dict[str, Any]:
        """What Servo is told of it."""
        options = self._options
        if not options.model:
            raise InvalidAgentError(f"the agent {options.name} has no model")
        if options.limits is not None:
            options.limits._check(options.name)
        told: dict[str, Any] = {
            "model": options.model,
            "instructions": options.instructions,
            "tools": [],
            "commands": [],
            "skills": list(options.skills),
            "settings": dict(options.settings),
            "memory": None,
            "subagents": [],
            "only_below": [],
            "hooks": [] if options.hooks is None else options.hooks._points(),
            "web": None,
            "mcp_servers": [],
            "context_files": False,
            "shell": (options.shell or Shell.scratch())._describe(),
            "key": _key_of(options),
        }
        if options.skills:
            told["commands"].append(SKILL)
        if options.on_question is not None:
            told["commands"].append(_ASK_USER)
        if options.permissions is not None:
            told["settings"]["permissions.mode"] = options.permissions
        for one in options.tools:
            if isinstance(one, Tool):
                told["tools"].append(one.told)
            elif isinstance(one, Memory):
                told["memory"] = {"user": one._user}
                told["settings"]["memory.remind"] = one._remind
            elif isinstance(one, Jobs):
                told["commands"].append(JOB)
            elif isinstance(one, Web):
                told["web"] = one._told
            elif isinstance(one, Mcp):
                told["mcp_servers"].append(one._told)
            else:
                told["context_files"] = True
        for below in options.agents:
            describe_below(below._options, options, told)
        # What is not there is not said.
        return {key: value for key, value in told.items() if value is not None}


class Agent(_Described):
    """An agent with what most need: your tools, the skills you name, and a way to ask whoever it
    talks to.

    Args:
        name: What you call it, with lower-case letters, digits, and hyphens.
        about: What it is for, in a sentence. The model of an agent that has it reads this to
            choose.
        model: The model it runs on, which is written `provider/model`. Each agent needs one, but
            for one that another has: it runs on the model of that one when nothing is said here.
        instructions: What the model reads first: what it is, whom it talks to, and what it is for.
        tools: Functions and objects with `@tool`, and those of Servo: `Web`, `Memory`, `Jobs`,
            `Mcp`, and `ContextFiles`.
        agents: Agents that the model can start, with its `agent` command. Each works on one task in
            a conversation of its own, and its answer comes back to this one.

            The model chooses by what an agent is for, so it needs `about`, and `instructions`. It
            has its own tools and no others: list the same tool in both when both are to have it.
            This agent does not get what only that one has.

            It works in the session and the shell of this one, so a `shell` of its own can only be
            the same one without writing. The `limits` of this one hold for both together, and its
            own, when it has some, for each task. Handlers, `hooks`, keys, settings, and further
            agents belong to this one. No session is opened when the other has such a thing of its
            own.
        skills: Folders of skills. Each has a folder for every skill, with a `SKILL.md`.
        hooks: Functions of yours that run at fixed points of each run.
        shell: The shell that the model has. Without this it is `Shell.scratch()`.
        permissions: Which lines of the shell run at once. Without this it is `all` in a sandboxed
            `Shell.scratch()`, where there is nothing to protect, and `manual` in any other. That
            one asks `on_permission` about each program that does more than read.

            The agent's own commands run in every mode, also in a pipe or a script, but for a tool
            that asks.
        limits: What each run may use. Without this it is 50 requests.
        on_permission: Decide what the model may run when that is not decided yet, such as a tool
            that asks. Without a handler it is refused. It can take as long as a person needs.
        on_question: Let the model ask whoever it talks to, with its `ask-user` command, and give
            the answer. It gets questions that are asked together one after the other, and the run
            always waits for them.
        api_key: The key of the provider. It goes to Servo over the connection, and is in no file
            and in the environment of no command.
        api_key_env: The variable that has the key of the provider. Without this it is the usual one
            of the provider, such as `ANTHROPIC_API_KEY`.
        home: Keep the sessions in this folder, so that `resume` can go on with one later. Without
            this each is deleted once it ends, and the rest, such as what `Memory` holds, goes with
            the program.

            Name it once, and use `clone` for what differs from user to user: each agent that is
            made with a home starts another `servo`, and one at a time uses a folder. Your own
            `~/.servo` is not one for an agent.
        servo: The `servo` program to start. Without this it is the one that came with this package.
        settings: Settings of Servo's config by their keys, such as `providers.local.base_url`. The
            files of an installed Servo are not read, so this is all the config there is.
    """

    def __init__(
        self,
        name: str,
        *,
        about: str | None = None,
        model: str | None = None,
        instructions: str = "",
        tools: Sequence[object] = (),
        agents: Sequence[Agent] = (),
        skills: Sequence[Path] = (),
        hooks: Hooks | None = None,
        shell: Shell | None = None,
        permissions: Permissions | None = None,
        limits: Limits | None = None,
        on_permission: OnPermission | None = None,
        on_question: OnQuestion | None = None,
        api_key: str | None = None,
        api_key_env: str | None = None,
        home: Path | None = None,
        servo: Path | None = None,
        settings: Mapping[str, Any] | None = None,
    ) -> None:
        self._made(name, _given(locals()))

    def clone(self, **more: Unpack[AgentChanges]) -> Self:
        """The same agent with `more`, such as the `Memory` of one user. Its `tools`, `agents`, and
        `settings` are added to those that are there, and the rest takes their place.

        Both run their sessions in one `servo`, unless the other has a `home`, a `servo`, or a
        `shell` of its own.
        """
        return self._clone(more)


class AgentLoop(_Described):
    """An agent that has only what you give it. `Agent` is the same with a few commands of Servo,
    and says what each argument is.

    Without any tool the model has the programs of the system and nothing of yours.
    """

    def __init__(
        self,
        name: str,
        *,
        model: str | None = None,
        instructions: str = "",
        tools: Sequence[object] = (),
        agents: Sequence[Agent] = (),
        hooks: Hooks | None = None,
        shell: Shell | None = None,
        permissions: Permissions | None = None,
        limits: Limits | None = None,
        on_permission: OnPermission | None = None,
        api_key: str | None = None,
        api_key_env: str | None = None,
        home: Path | None = None,
        servo: Path | None = None,
        settings: Mapping[str, Any] | None = None,
    ) -> None:
        self._made(name, _given(locals()))

    def clone(self, **more: Unpack[LoopChanges]) -> Self:
        """The same with `more`, as `Agent.clone` has it."""
        other = next((one for one in ("about", "skills", "on_question") if one in more), None)
        if other is not None:
            raise InvalidAgentError(f"an AgentLoop has no {other}, which an Agent has")
        return self._clone(more)


def _given(names: Mapping[str, Any]) -> dict[str, Any]:
    """The arguments of a constructor."""
    return {name: one for name, one in names.items() if name not in ("self", "name", "__class__")}


def _key_of(options: Options) -> str | None:
    """The key of the provider. Servo says so when it needs one and has none."""
    if options.api_key is not None:
        return options.api_key
    if options.api_key_env is not None:
        key = os.environ.get(options.api_key_env)
        if not key:
            raise InvalidAgentError(f"the variable {options.api_key_env} has no key in it")
        return key
    names = key_variables((options.model or "").partition("/")[0])
    return next((os.environ[name] for name in names if os.environ.get(name)), None)


_KEYS: dict[str, tuple[str, ...]] = {
    "google": ("GEMINI_API_KEY", "GOOGLE_API_KEY"),
    "opencode-go": ("OPENCODE_API_KEY",),
    "vercel": ("AI_GATEWAY_API_KEY",),
    "zai": ("ZHIPU_API_KEY",),
    "zai-coding": ("ZHIPU_API_KEY",),
}


def key_variables(provider: str) -> tuple[str, ...]:
    """The variables that the key of `provider` is looked for in, the first one first."""
    return _KEYS.get(provider) or (f"{provider.upper().replace('-', '_')}_API_KEY",)


def _needs(kind: str | None) -> RefusedError:
    """Why nothing was opened, where an app would ask its owner."""
    problem, hint = "the session needs something that a program cannot give it", ""
    if kind == "provider":
        problem = "the provider of the model is not set up"
        hint = (
            "give the agent a key with api_key, and a provider that Servo does not know its "
            "providers.<name>.base_url in settings"
        )
    elif kind in ("locked", "stop_old"):
        problem, hint = "the session is open in another program", "close it there first"
    return RefusedError("not_available", problem, hint)
