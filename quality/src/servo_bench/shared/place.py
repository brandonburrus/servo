"""Where a trial runs: a folder of its own, and a container around it."""

from __future__ import annotations

import os
import subprocess
import uuid
from collections.abc import Sequence
from dataclasses import dataclass, field
from pathlib import Path

INSIDE = "/trial"


@dataclass(frozen=True)
class Place:
    """How to run ``servo`` for a trial whose files are under ``root``.

    With an image the model sees the trial and nothing else of this machine, the checks and
    their answers above all. Without one its commands run here as they are.
    """

    root: Path
    servo: Path
    image: str | None = None
    network: str | None = None
    # Names of variables that go in with the value they have here.
    keys: tuple[str, ...] = ()
    name: str = field(default_factory=lambda: f"servo-eval-{uuid.uuid4().hex[:12]}")

    @property
    def work(self) -> Path:
        return self.root / "work"

    @property
    def home(self) -> Path:
        return self.root / "home"

    @property
    def user(self) -> Path:
        return self.root / "user"

    def _env(self) -> dict[str, str]:
        root = INSIDE if self.image else str(self.root)
        return {
            "HOME": f"{root}/user",
            "SERVO_HOME": f"{root}/home",
            "TERM": "dumb",
        }

    def env(self) -> dict[str, str]:
        """The environment of the process that is started here."""
        if self.image:
            return dict(os.environ)
        kept = {name: os.environ[name] for name in ("PATH", *self.keys) if name in os.environ}
        return kept | self._env()

    def command(self, args: Sequence[str]) -> list[str]:
        if not self.image:
            return [str(self.servo), *args]
        command = ["docker", "run", "--rm", "--interactive", "--init", "--name", self.name]
        command += ["--user", f"{os.getuid()}:{os.getgid()}", "--cap-drop", "ALL"]
        command += ["--security-opt", "no-new-privileges", "--memory", "3g", "--pids-limit", "512"]
        if self.network:
            command += ["--network", self.network]
        # Not the whole folder: what the other files say about the trial would give it away.
        for folder in (self.work, self.home, self.user):
            command += ["--volume", f"{folder}:{INSIDE}/{folder.name}"]
        command += ["--volume", f"{self.servo}:/usr/local/bin/servo:ro"]
        command += ["--workdir", f"{INSIDE}/work"]
        for name, value in self._env().items():
            command += ["--env", f"{name}={value}"]
        for name in self.keys:
            command += ["--env", name]
        return [*command, self.image, "servo", *args]

    @property
    def cwd(self) -> str:
        """The folder of the work, as Servo sees it."""
        return f"{INSIDE}/work" if self.image else str(self.work)

    def stop(self) -> None:
        """End what a run that took too long left behind."""
        if self.image:
            subprocess.run(["docker", "kill", self.name], capture_output=True, check=False)
