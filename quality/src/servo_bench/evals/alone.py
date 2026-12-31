"""Runs code that a model wrote, to grade it, where it finds neither a key nor the answers.

A process of the same user could read the environment and the open files of this one in ``/proc``,
so an environment without the key is not enough. With an image it runs in a container of its own,
without a network. Without one, the model's commands run on this machine anyway.
"""

from __future__ import annotations

import os
import subprocess
import sys
import uuid
from collections.abc import Sequence
from pathlib import Path

_image: str | None = None


class NoGrade(subprocess.SubprocessError):
    """Docker failed, which says nothing about the answer."""


def use(image: str | None) -> None:
    """Say once for the whole run which image to grade in."""
    global _image
    _image = image


def run_python(
    args: Sequence[str],
    folder: Path,
    *,
    seconds: int,
    given: bytes = b"",
    reads: Sequence[Path] = (),
) -> bytes | None:
    """What Python prints with ``args``, or None when it fails or takes too long.

    It starts in ``folder``, which it can change, and sees the paths in ``reads``, all of them
    under the names that they have here.
    """
    name = f"servo-grade-{uuid.uuid4().hex[:12]}"
    if _image is None:
        command = [sys.executable, *args]
    else:
        command = ["docker", "run", "--rm", "--interactive", "--init", "--name", name]
        command += ["--network", "none", "--user", f"{os.getuid()}:{os.getgid()}"]
        command += ["--cap-drop", "ALL", "--security-opt", "no-new-privileges"]
        command += ["--memory", "2g", "--pids-limit", "256", "--workdir", str(folder)]
        command += ["--volume", f"{folder}:{folder}"]
        for path in reads:
            command += ["--volume", f"{path}:{path}:ro"]
        command += [_image, "python3", *args]
    try:
        done = subprocess.run(
            command,
            input=given,
            capture_output=True,
            # The container takes a moment to start.
            timeout=seconds if _image is None else seconds + 30,
            check=False,
            cwd=folder,
            env={"PATH": "/usr/local/bin:/usr/bin:/bin"} if _image is None else None,
        )
    except subprocess.TimeoutExpired:
        if _image is not None:
            subprocess.run(["docker", "kill", name], capture_output=True, check=False)
        return None
    if _image is not None and done.returncode == 125:
        raise NoGrade(f"docker: {done.stderr.decode(errors='replace').strip()[-300:]}")
    return done.stdout if done.returncode == 0 else None
