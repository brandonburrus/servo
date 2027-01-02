"""How an agent is told of as one that another can start.

It works in the session of the one above it, so some things can only be that one's. What would not
hold below is an error, because whoever wrote it relies on it.
"""

from __future__ import annotations

import json
import re
from typing import TYPE_CHECKING, Any

from ._built_in import JOB, Jobs, Mcp, Memory, Web
from ._errors import InvalidAgentError
from ._shell import Shell
from ._tool import Tool

if TYPE_CHECKING:
    from ._agent import Options

# The command that opens the skills of an agent.
SKILL = "skill"


def describe_below(below: Options, above: Options, told: dict[str, Any]) -> None:
    """Tell `told`, which is what Servo is told of `above`, of the agent `below`."""

    def only_above(what: str) -> InvalidAgentError:
        return InvalidAgentError(
            f"the agent {below.name} has {what} of its own, which only the agent above it can have"
        )

    if below.limits is not None:
        below.limits._check(below.name)
    own = _own_thing(below, above)
    if own is not None:
        raise only_above(own)

    commands: list[str] = []

    def adds(*names: str) -> None:
        """It has these, which the agent above it does not."""
        commands.extend(names)
        told["only_below"].extend(names)

    others = [one for agent in above.agents for one in agent._options.tools]
    for one in below.tools:
        if isinstance(one, Tool):
            name = one.name
            there = next(
                it for it in (*above.tools, *others) if isinstance(it, Tool) and it.name == name
            )
            if not there.is_same(one):
                raise only_above(f"another tool {name}")
            # One that two of them have is told once.
            if any(it["name"] == name for it in told["tools"]):
                commands.append(name)
            else:
                told["tools"].append(one.told)
                adds(name)
        elif isinstance(one, Memory):
            if one not in above.tools:
                raise only_above("a memory")
            commands.append("memory")
        elif isinstance(one, Jobs):
            if JOB in told["commands"]:
                commands.append(JOB)
            else:
                told["commands"].append(JOB)
                adds(JOB)
        elif isinstance(one, Web):
            names = ["fetch", "search"] if "search" in one._told else ["fetch"]
            if told["web"] is None:
                told["web"] = one._told
                adds(*names)
            elif told["web"] == one._told:
                commands.extend(names)
            else:
                raise only_above("another Web")
        elif isinstance(one, Mcp):
            name = one.name
            if not re.fullmatch(r"[a-z0-9]+(-[a-z0-9]+)*", name):
                # Servo makes a command from any other name, which is not known here.
                raise InvalidAgentError(
                    f"the MCP server {json.dumps(name)} of the agent {below.name} needs a name of "
                    "lower-case letters, digits, and hyphens"
                )
            server = next((it for it in told["mcp_servers"] if it["name"] == name), None)
            if server is None:
                told["mcp_servers"].append(one._told)
                adds(f"mcp-{name}")
            elif server == one._told:
                commands.append(f"mcp-{name}")
            else:
                raise only_above(f"another MCP server {name}")
        else:
            raise only_above("context files")
    if below.skills:
        commands.append(SKILL)
    described = {
        "name": below.name,
        "about": below.about or "",
        "instructions": below.instructions,
        "model": below.model,
        "commands": commands,
        "limits": None if below.limits is None else below.limits._spend(),
        "read_only": below.shell is not None and below.shell._read_only,
    }
    # What is not there is not said.
    told["subagents"].append({key: one for key, one in described.items() if one is not None})


def _own_thing(below: Options, above: Options) -> str | None:
    """What `below` has that holds for a whole session, where that is not what `above` has."""

    def is_same(*names: str) -> bool:
        return all(getattr(below, one) in (None, getattr(above, one)) for one in names)

    settings = all(
        key in above.settings and above.settings[key] == value
        for key, value in below.settings.items()
    )
    hooks = below.hooks
    rules = [
        (not below.agents, "agents"),
        (hooks is None or (not hooks._points() and hooks.run_end is None), "hooks"),
        (below.on_permission is None, "on_permission"),
        (below.on_question is None, "on_question"),
        (below.limits is None or below.limits.seconds is None, "a limit of time"),
        (is_same("api_key", "api_key_env"), "a key"),
        (settings and is_same("permissions"), "settings or permissions"),
        (
            below.shell is None or below.shell._is_within(above.shell or Shell.scratch()),
            "a shell",
        ),
        (is_same("home"), "a home"),
        (is_same("servo"), "a servo"),
        (not below.skills or below.skills == above.skills, "skills"),
    ]
    return next((what for holds, what in rules if not holds), None)
