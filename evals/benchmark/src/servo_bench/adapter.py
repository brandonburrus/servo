"""Harbor installed-agent adapter for the Servo CLI."""

from __future__ import annotations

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
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext, ModelUsage
from harbor.models.model_api_format import ModelApiFormat

from servo_bench.events import (
    SERVO_EXIT_CODE,
    SERVO_JSONL,
    SERVO_STDERR,
    parse_completion_jsonl,
    parse_usage_jsonl,
)
from servo_bench.pricing import UnknownModelError, normalize_model, pricing_for_model

REMOTE_SERVO_PATH = "/installed-agent/servo"
REMOTE_INSTRUCTION_PATH = "/tmp/servo-instruction.txt"
REMOTE_SERVO_HOME = "/tmp/servo-home"

_RUNTIME_ID_RE = re.compile(r"^SERVO_BENCH_RUNTIME_ID ([0-9]+) ([0-9]+)$", re.MULTILINE)


def parse_version(stdout: str) -> str:
    """Return the version token from ``servo --version`` output."""
    tokens = stdout.split()
    return tokens[0] if tokens else ""


def build_run_env(connection: ResolvedModelConnection, model_name: str | None) -> dict[str, str]:
    """Map a Harbor model connection onto Servo's runtime environment."""
    env = dict(connection.env or {})
    provider = connection.provider or ""
    model_id = connection.model_id or ""
    model = f"{provider}/{model_id}" if provider and model_id else (model_name or "")
    if not model:
        raise ValueError("SERVO_MODEL requires a model name")

    env["SERVO_MODEL"] = model
    env["SERVO_API_KEY_ENV"] = "OPENAI_API_KEY"
    if connection.api_key and "OPENAI_API_KEY" not in env:
        env["OPENAI_API_KEY"] = connection.api_key
    if "SERVO_BASE_URL" not in env:
        base_url = connection.execution_base_url or connection.inference_base_url
        if base_url:
            env["SERVO_BASE_URL"] = base_url
    if not env.get("SERVO_HOME"):
        env["SERVO_HOME"] = REMOTE_SERVO_HOME
    return env


def build_run_command(
    *,
    logs_dir: PurePosixPath,
    instruction_path: PurePosixPath,
) -> str:
    """Build the container-side shell wrapper that records Servo's result."""
    servo = shlex.quote(REMOTE_SERVO_PATH)
    logs = shlex.quote(logs_dir.as_posix())
    instruction = shlex.quote(instruction_path.as_posix())
    jsonl = shlex.quote((logs_dir / SERVO_JSONL).as_posix())
    stderr = shlex.quote((logs_dir / SERVO_STDERR).as_posix())
    exit_code = shlex.quote((logs_dir / SERVO_EXIT_CODE).as_posix())
    return (
        f'mkdir -p {logs} "${{SERVO_HOME:-{REMOTE_SERVO_HOME}}}" || exit 1; '
        f"{servo} run --permissions all --no-stream --json - "
        f"< {instruction} > {jsonl} 2> {stderr}; "
        f"rc=$?; printf '%s\\n' \"$rc\" > {exit_code}; exit 0"
    )


class ServoAgent(BaseInstalledAgent):
    """Run the Servo binary inside a Harbor environment."""

    capabilities: ClassVar[AgentCapabilities] = AgentCapabilities(base_url=True)
    MODEL_CONNECTION: ClassVar[ModelConnectionSpec] = ModelConnectionSpec(
        default_provider="openai",
        agent_provider_access=ProviderAccess(
            api_key_candidate_names=["OPENAI_API_KEY"],
            base_url_candidate_names=["OPENAI_BASE_URL", "OPENAI_API_BASE"],
        ),
        api_key_destination_names={"default": "OPENAI_API_KEY"},
        base_url_destination_names={"default": "SERVO_BASE_URL"},
        supported_api_formats=[ModelApiFormat.OPENAI_CHAT_COMPLETIONS],
        default_api_format_by_provider={"default": ModelApiFormat.OPENAI_CHAT_COMPLETIONS},
        inject_default_base_url=True,
    )

    def __init__(self, *args: Any, servo_bin: str, **kwargs: Any) -> None:
        self._servo_bin = str(servo_bin)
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
        env = build_run_env(self.model_connection, self.model_name)
        command = build_run_command(
            logs_dir=self.environment_logs_dir,
            instruction_path=PurePosixPath(REMOTE_INSTRUCTION_PATH),
        )
        await self.exec_as_agent(environment, command=command, env=env)

    @override
    def populate_context_post_run(self, context: AgentContext) -> None:
        path = self.logs_dir / SERVO_JSONL
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            return
        usage = parse_usage_jsonl(text)
        completions = parse_completion_jsonl(text)
        model_name = self.model_name or "unknown"
        canonical: str | None = None
        cost: float | None = None
        try:
            canonical = normalize_model(model_name)
            pricing = pricing_for_model(canonical)
            cost = float(
                pricing.cost_usd(
                    input_tokens=usage.input_tokens,
                    cached_tokens=usage.cached_tokens,
                    output_tokens=usage.output_tokens,
                )
            )
        except UnknownModelError:
            pass

        context.n_input_tokens = usage.input_tokens
        context.n_cache_tokens = usage.cached_tokens
        context.n_output_tokens = usage.output_tokens
        context.cost_usd = cost
        key = canonical or model_name
        context.model_usage = {
            key: ModelUsage(
                n_input_tokens=usage.input_tokens,
                n_cache_tokens=usage.cached_tokens,
                n_output_tokens=usage.output_tokens,
                cost_usd=cost,
            )
        }
        if completions:
            metadata = dict(context.metadata or {})
            metadata["servo_turn_completions"] = [
                {
                    "reason": completion.reason,
                    "turn_id": completion.turn_id,
                    "stopped_by": dict(completion.stopped_by) if completion.stopped_by else None,
                }
                for completion in completions
            ]
            context.metadata = metadata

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


__all__ = [
    "REMOTE_INSTRUCTION_PATH",
    "REMOTE_SERVO_HOME",
    "REMOTE_SERVO_PATH",
    "ServoAgent",
    "build_run_command",
    "build_run_env",
    "parse_version",
]
