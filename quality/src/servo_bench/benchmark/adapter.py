"""How Harbor installs and runs Servo and OpenCode in the container of a task."""

from __future__ import annotations

import json
import re
import shlex
import tempfile
from collections.abc import Mapping
from pathlib import Path, PurePosixPath
from typing import Any, ClassVar, override

from harbor.agents.agent_auth_resolution import (
    ModelConnectionSpec,
    ProviderAccess,
    ResolvedModelConnection,
    require_model_api_key,
)
from harbor.agents.capabilities import AgentCapabilities
from harbor.agents.installed.base import BaseInstalledAgent
from harbor.agents.installed.opencode import OpenCode
from harbor.environments.base import BaseEnvironment, ExecResult
from harbor.models.agent.context import AgentContext
from harbor.models.model_api_format import ModelApiFormat

from servo_bench.shared.model import KEY

REMOTE_SERVO_PATH = "/installed-agent/servo"
REMOTE_OPENCODE_PATH = "/usr/local/bin/opencode"
REMOTE_INSTRUCTION_PATH = "/tmp/servo-instruction.txt"

# In the folder of logs, which Harbor brings back, also when the time ran out.
SERVO_HOME = "servo-home"
SERVO_JSONL = "servo.jsonl"
SERVO_STDERR = "servo.stderr"
SERVO_EXIT_CODE = "servo.exit_code"

_RUNTIME_ID_RE = re.compile(r"^SERVO_BENCH_RUNTIME_ID ([0-9]+) ([0-9]+)$", re.MULTILINE)


def parse_version(stdout: str) -> str:
    """Return the version token from ``servo --version`` output."""
    tokens = stdout.split()
    return tokens[0] if tokens else ""


def build_run_command(
    *,
    logs_dir: PurePosixPath,
    instruction_path: PurePosixPath,
    config: Mapping[str, Any],
    limit_usd: float,
    seconds: int,
) -> str:
    """Build the container-side shell wrapper that records Servo's result."""

    def log(name: str) -> str:
        return shlex.quote((logs_dir / name).as_posix())

    home = log(SERVO_HOME)
    return (
        f"mkdir -p -m 700 {home} || exit 1; "
        f"printf '%s' {shlex.quote(json.dumps(config))} > {home}/config.json; "
        f"SERVO_HOME={home} {shlex.quote(REMOTE_SERVO_PATH)} run --json --trust "
        f"--permissions all --max-cost {limit_usd:.4f} --max-time {seconds}s - "
        f"< {shlex.quote(instruction_path.as_posix())} "
        f"> {log(SERVO_JSONL)} 2> {log(SERVO_STDERR)}; "
        f"rc=$?; printf '%s\\n' \"$rc\" > {log(SERVO_EXIT_CODE)}; exit 0"
    )


class ServoAgent(BaseInstalledAgent):
    """Run the Servo binary inside a Harbor environment."""

    capabilities: ClassVar[AgentCapabilities] = AgentCapabilities(skills=True)
    MODEL_CONNECTION: ClassVar[ModelConnectionSpec] = ModelConnectionSpec(
        agent_provider_access=ProviderAccess(
            api_key_candidate_names=[KEY], base_url_candidate_names=[]
        ),
        api_key_destination_names={"default": KEY},
        supported_api_formats=[ModelApiFormat.OPENAI_CHAT_COMPLETIONS],
        default_api_format_by_provider={"default": ModelApiFormat.OPENAI_CHAT_COMPLETIONS},
    )

    def __init__(
        self,
        *args: Any,
        servo_bin: str,
        servo_config: Mapping[str, Any],
        limit_usd: float,
        seconds: int,
        **kwargs: Any,
    ) -> None:
        self._servo_bin = str(servo_bin)
        self._servo_config = servo_config
        self._limit_usd = limit_usd
        self._seconds = seconds
        super().__init__(*args, **kwargs)

    @staticmethod
    @override
    def name() -> str:
        return "servo"

    @classmethod
    @override
    def check_model_credentials(
        cls,
        connection: ResolvedModelConnection,
        *,
        kwargs: dict[str, Any],
        env: Mapping[str, str],
        explicit_env: Mapping[str, str] | None = None,
    ) -> None:
        del kwargs, env, explicit_env
        require_model_api_key(connection, cls.name())

    @override
    async def install(self, environment: BaseEnvironment) -> None:
        binary = Path(self._servo_bin)
        if not binary.is_file():
            raise FileNotFoundError(f"servo binary not found: {binary}")
        await environment.upload_file(binary, REMOTE_SERVO_PATH)
        await self.exec_as_root(
            environment,
            command=f"chmod 0755 {shlex.quote(REMOTE_SERVO_PATH)}",
        )

    @override
    async def configure(self, environment: BaseEnvironment) -> None:
        await self._ensure_agent_owned_dir(environment, self.environment_logs_dir)

    @override
    def get_version_command(self) -> str | None:
        return f"{shlex.quote(REMOTE_SERVO_PATH)} --version"

    @override
    def parse_version(self, stdout: str) -> str:
        return parse_version(stdout)

    @override
    async def run(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
    ) -> None:
        del context
        identity = await self._agent_identity(environment)
        await self._upload_instruction(environment, instruction, identity)
        # Some tasks bring skills, in a folder of the container.
        skills = {"skills": {"global_dirs": [self.skills_dir]}} if self.skills_dir else {}
        command = build_run_command(
            logs_dir=self.environment_logs_dir,
            instruction_path=PurePosixPath(REMOTE_INSTRUCTION_PATH),
            config={**self._servo_config, **skills},
            limit_usd=self._limit_usd,
            seconds=self._seconds,
        )
        await self.exec_as_agent(environment, command=command, env=dict(self.model_connection.env))

    @override
    def populate_context_post_run(self, context: AgentContext) -> None:
        """Nothing: `servo usage` reads the home that comes back, agents and titles included."""

    async def _agent_identity(self, environment: BaseEnvironment) -> tuple[str, str]:
        result = await self.exec_as_agent(
            environment,
            command='printf "\\nSERVO_BENCH_RUNTIME_ID %s %s\\n" "$(id -u)" "$(id -g)"',
        )
        match = _RUNTIME_ID_RE.search(result.stdout or "")
        if match is None:
            raise RuntimeError("could not determine the agent runtime uid/gid for /logs/agent")
        return match.group(1), match.group(2)

    async def _upload_instruction(
        self,
        environment: BaseEnvironment,
        instruction: str,
        identity: tuple[str, str],
    ) -> None:
        with tempfile.NamedTemporaryFile("w", encoding="utf-8", delete=False) as handle:
            handle.write(instruction)
            local_path = Path(handle.name)
        try:
            await environment.upload_file(local_path, REMOTE_INSTRUCTION_PATH)
        finally:
            local_path.unlink(missing_ok=True)
        uid, gid = identity
        quoted = shlex.quote(REMOTE_INSTRUCTION_PATH)
        await self.exec_as_root(
            environment,
            command=f"chown {uid}:{gid} {quoted} && chmod 600 {quoted}",
        )

    async def _ensure_agent_owned_dir(
        self, environment: BaseEnvironment, path: PurePosixPath
    ) -> None:
        # The image may set USER while Harbor's default_user is unset, so use
        # the actual agent identity rather than relying on default_user.
        uid, gid = await self._agent_identity(environment)
        quoted = shlex.quote(path.as_posix())
        await self.exec_as_root(
            environment,
            command=(f"mkdir -p {quoted} && chown -R {uid}:{gid} {quoted} && chmod 700 {quoted}"),
        )


class OpenCodeAgent(OpenCode):
    """Harbor's OpenCode with a binary from this machine, so that nothing is installed."""

    def __init__(self, *args: Any, opencode_bin: str, **kwargs: Any) -> None:
        self._opencode_bin = str(opencode_bin)
        super().__init__(*args, **kwargs)

    @override
    async def install(self, environment: BaseEnvironment) -> None:
        await self.ensure_system_dependencies(environment, ("coreutils",))
        await environment.upload_file(Path(self._opencode_bin), REMOTE_OPENCODE_PATH)
        await self.exec_as_root(environment, command=f"chmod 0755 {REMOTE_OPENCODE_PATH}")

    @override
    async def exec_as_agent(
        self,
        environment: BaseEnvironment,
        command: str,
        env: dict[str, str] | None = None,
        **rest: Any,
    ) -> ExecResult:
        """Without the pretended repository that Harbor asks for.

        Outside a repository it makes OpenCode 1.19 end with a broken pipe after its work.
        """
        kept = {name: value for name, value in (env or {}).items() if name != "OPENCODE_FAKE_VCS"}
        return await super().exec_as_agent(environment, command, env=kept, **rest)
