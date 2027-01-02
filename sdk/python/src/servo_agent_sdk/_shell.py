from __future__ import annotations

import os
from collections.abc import Sequence
from dataclasses import dataclass, replace
from typing import Any, Union

from ._errors import InvalidAgentError

Path = Union[str, "os.PathLike[str]"]


@dataclass(frozen=True)
class Shell:
    """A real shell for the model, with the programs of the system. Make one with `Shell.scratch` or
    `Shell.workspace`.

    Servo's sandbox holds it to the folder that you name here and one for temporary files. A session
    cannot be opened on a system where that sandbox does not run.

    Everything runs in a `scratch` shell. In any other the model needs a yes for a program that does
    more than read: give the agent `on_permission`, or let everything run with `permissions="all"`.

    `allow_hosts` are the hosts it reaches, each as `example.com`, `example.com:443`, or
    `*.example.com`.

    `unsandboxed` runs it without a sandbox. The model can then do all that the user of your program
    can. That includes reading the memory and the environment of your program, with every key in
    them. Use it only where something else holds the program, such as a container that has nothing
    to lose.
    """

    _folder: str | None
    _allow_hosts: tuple[str, ...]
    _unsandboxed: bool
    _read_only: bool

    @staticmethod
    def scratch(*, allow_hosts: Sequence[str] = (), unsandboxed: bool = False) -> Shell:
        """A shell in an empty folder of the session, which is deleted with it. It reaches no other
        file of anybody's, and no network."""
        return Shell(None, _hosts(allow_hosts), unsandboxed, False)

    @staticmethod
    def workspace(
        folder: Path,
        *,
        read_only: bool = False,
        allow_hosts: Sequence[str] = (),
        unsandboxed: bool = False,
    ) -> Shell:
        """A shell that reads and writes `folder`, which all sessions of the agent share. It reaches
        no file beside that one, and no network. With `read_only` it cannot write there, and still
        has a folder for temporary files.

        What is in the folder is data: an `AGENTS.md`, a skill, or a hook in it is not read by
        Servo.
        """
        return Shell(os.fspath(folder), _hosts(allow_hosts), unsandboxed, read_only)

    def _is_within(self, above: Shell) -> bool:
        """Whether it is `above`, or that one without writing."""
        return self == above or self == replace(above, _read_only=True)

    def _describe(self) -> dict[str, Any]:
        """What Servo is told of it."""
        return {
            "workspace": None if self._folder is None else _real(self._folder),
            "read_only": self._read_only,
            "allow_hosts": list(self._allow_hosts),
            "unsandboxed": self._unsandboxed,
            "home": user_home(),
        }


def _hosts(hosts: Sequence[str]) -> tuple[str, ...]:
    return tuple(list_of(hosts, "allow_hosts"))


def list_of(given: Sequence[Any] | None, what: str) -> Sequence[Any]:
    """`given`, which is easily written as one text instead of a list with it."""
    if isinstance(given, (str, bytes)):
        raise InvalidAgentError(f"{what} is a list, and not the text {given!r}")
    return list(given or ())


def _real(folder: str) -> str:
    try:
        return os.path.realpath(folder, strict=True)
    except OSError as error:
        raise InvalidAgentError(f"{folder}: {error.strerror}") from None


def user_home() -> str | None:
    """The home folder of whoever runs this program."""
    home = os.path.expanduser("~")
    return home if os.path.isabs(home) else None
