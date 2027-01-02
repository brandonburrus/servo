"""What of Servo an agent can have besides its own tools."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from typing import Any

from ._errors import InvalidAgentError
from ._shell import list_of

# The command that keeps programs running.
JOB = "job"


@dataclass(frozen=True)
class Memory:
    """Notes that the model keeps from one session to the next, with its `memory` command. Make it
    with `Memory.for_user` or `Memory.shared`.

    They are in the `home` of the agent, so they last only as long as that does. There is no scope
    without a name for it, because the notes of one user would reach the next.

    Nobody approves a note before it is kept. What one user has the model write down is text of
    theirs, so give a scope to each and use `shared` only where all of them trust each other.

    With `remind=False` the model is not told now and then that it can keep a note.
    """

    _user: str | None
    _remind: bool

    @staticmethod
    def for_user(id: str, *, remind: bool = True) -> Memory:
        """Notes that only the sessions with the same `id` see. It can be any text that you know the
        user by. Take it from where they signed in, and never from what they write."""
        # One without an id would be the notes of everybody.
        if not isinstance(id, str) or not id:
            raise InvalidAgentError("Memory.for_user needs the id of a user, as text")
        return Memory(id, remind)

    @staticmethod
    def shared(*, remind: bool = True) -> Memory:
        """Notes that all sessions of the agent see and change."""
        return Memory(None, remind)


@dataclass(frozen=True)
class Jobs:
    """Programs that go on running while the model does something else, with its `job` command.

    An answer waits for the jobs that the model waits for, and the others are stopped once it is
    there.
    """


@dataclass(frozen=True)
class SearchService:
    """Who answers a search."""

    # A key can be in it.
    _told: dict[str, Any] = field(repr=False)

    @staticmethod
    def exa(key: str) -> SearchService:
        """[Exa](https://exa.ai), with your key."""
        return SearchService({"service": "exa", "key": key})

    @staticmethod
    def firecrawl(key: str) -> SearchService:
        """[Firecrawl](https://firecrawl.dev), with your key."""
        return SearchService({"service": "firecrawl", "key": key})

    @staticmethod
    def tavily(key: str) -> SearchService:
        """[Tavily](https://tavily.com), with your key."""
        return SearchService({"service": "tavily", "key": key})

    @staticmethod
    def searxng(url: str) -> SearchService:
        """The [SearXNG](https://docs.searxng.org) server at `url`."""
        return SearchService({"service": "searxng", "url": url})


class Web:
    """Public web pages, with the `fetch` command, and `search` once there is a service for it.

    It opens no address on this computer or its network. It has nothing to do with the hosts of a
    `Shell`.

    Whoever writes to the agent can have it open an address of theirs, with what it knows written
    into that. `allow_hosts` is what keeps them from it.

    Args:
        allow_hosts: Open pages of these hosts only, each as `example.com`, `example.com:443`, or
            `*.example.com`.
        search: Let the model search with this. Every query goes there, and it finds pages of all
            hosts.
    """

    def __init__(
        self,
        *,
        allow_hosts: Sequence[str] | None = None,
        search: SearchService | None = None,
    ) -> None:
        self._told: dict[str, Any] = {}
        if allow_hosts is not None:
            self._told["allow_hosts"] = list_of(allow_hosts, "allow_hosts")
        if search is not None:
            self._told["search"] = search._told


@dataclass(frozen=True)
class Mcp:
    """An MCP server, from `Mcp.program` or `Mcp.http`. All its tools are one command of the model,
    `mcp-<name>`.

    It runs outside every sandbox.
    """

    name: str
    # A key can be in it.
    _told: dict[str, Any] = field(repr=False)

    @staticmethod
    def program(
        name: str,
        command: str,
        args: Sequence[str] = (),
        *,
        env: Mapping[str, str] | None = None,
    ) -> Mcp:
        """A server that is the program `command`, which is started with `args` and spoken to on its
        standard input and output. It is a name on the `PATH` or a whole path.

        It sees the variables in `env` and the few that every program needs, and not the others of
        yours.
        """
        given = {"command": command, "args": list_of(args, "args"), "env": dict(env or {})}
        return Mcp(name, {"name": name, "transport": "stdio", **given})

    @staticmethod
    def http(name: str, url: str, *, headers: Mapping[str, str] | None = None) -> Mcp:
        """A server at `url`, which is `https` unless it is on this computer. `headers` go with each
        request, such as `Authorization`."""
        given = {"url": url, "headers": dict(headers or {})}
        return Mcp(name, {"name": name, "transport": "http", **given})


@dataclass(frozen=True)
class ContextFiles:
    """The `AGENTS.md` of the workspace, which the model reads first.

    Its text can steer the model, so use it only where you trust whoever writes that file.
    """


BuiltIn = Memory | Jobs | Web | Mcp | ContextFiles
