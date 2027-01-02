"""Where the `servo` is that runs the sessions, and where it keeps its files."""

from __future__ import annotations

import os
import platform
import shutil
import sys
import tempfile
from dataclasses import dataclass

from ._errors import NoServoError, message_of
from ._shell import Path

# How the folders begin that go with a program.
_PREFIX = "servo-agent-home-"


def find_servo(named: Path | None) -> str:
    """The `servo` to start: the one that was named, the one that came with this package, or the
    one on the `PATH`."""
    if sys.platform == "win32":
        raise NoServoError("it runs on macOS and Linux only")
    name = "servo" if named is None else os.path.expanduser(os.fspath(named))
    if "/" in name:
        return os.path.abspath(name)
    if named is None:
        carried = os.path.join(os.path.dirname(os.path.abspath(__file__)), "bin", "servo")
        if os.path.isfile(carried):
            return carried
    found = shutil.which(name)
    if found:
        return os.path.abspath(found)
    if named is not None:
        raise NoServoError(f"there is no {name} on the PATH")
    raise NoServoError(
        f"none came with this package for {sys.platform} on {platform.machine()}. Name a program "
        "with `servo`"
    )


@dataclass(frozen=True)
class Home:
    """A folder for the files of Servo. One that is temporary goes with its `servo`."""

    path: str
    is_temporary: bool

    def remove(self) -> None:
        if self.is_temporary:
            shutil.rmtree(self.path, ignore_errors=True)


def make_home(kept: Path | None) -> Home:
    """The folder at `kept`, which stays, or a new one that nobody else can read."""
    try:
        if kept is None:
            return Home(tempfile.mkdtemp(prefix=_PREFIX), True)
        path = os.path.abspath(os.path.expanduser(os.fspath(kept)))
        os.makedirs(path, mode=0o700, exist_ok=True)
        return Home(path, False)
    except OSError as error:
        raise NoServoError(
            f"the folder for its files cannot be made: {message_of(error)}"
        ) from None
