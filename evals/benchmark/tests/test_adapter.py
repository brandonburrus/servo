import asyncio
from dataclasses import dataclass, replace
from pathlib import Path, PurePosixPath

import pytest
from harbor.agents.agent_auth_resolution import (
    MissingModelCredentialError,
    ResolvedModelConnection,
)
from harbor.environments.base import ExecResult
from harbor.models.agent.context import AgentContext

from servo_bench.adapter import (
    REMOTE_INSTRUCTION_PATH,
    REMOTE_SERVO_HOME,
    REMOTE_SERVO_PATH,
    ServoAgent,
    build_run_command,
    build_run_env,
    parse_version,
)
from servo_bench.pricing import CANONICAL_MODEL


def _agent(
    tmp_path: Path,
    model_name: str = CANONICAL_MODEL,
    servo_bin: str = "/host/servo",
) -> ServoAgent:
    return ServoAgent(
        logs_dir=tmp_path,
        model_name=model_name,
        servo_bin=servo_bin,
    )


@dataclass
class _UploadCall:
    source: Path
    target: str
    content: str | None


@dataclass
class _ExecCall:
    command: str
    user: str | int | None
    env: dict[str, str] | None


class _FakeEnvironment:
    def __init__(
        self,
        *,
        identity: tuple[int, int] = (1000, 1000),
        fail_upload_target: str | None = None,
    ) -> None:
        self._identity = identity
        self._fail_upload_target = fail_upload_target
        self.uploads: list[_UploadCall] = []
        self.execs: list[_ExecCall] = []

    async def upload_file(self, source_path: Path | str, target_path: str) -> None:
        source = Path(source_path)
        if target_path == self._fail_upload_target:
            self.uploads.append(_UploadCall(source=source, target=target_path, content=None))
            raise OSError("upload failed")
        content = source.read_text(encoding="utf-8")
        self.uploads.append(_UploadCall(source=source, target=target_path, content=content))

    async def exec(
        self,
        *,
        command: str,
        user: str | int | None = None,
        env: dict[str, str] | None = None,
        cwd: str | None = None,
        timeout_sec: int | None = None,
    ) -> ExecResult:
        del cwd, timeout_sec
        self.execs.append(
            _ExecCall(command=command, user=user, env=dict(env) if env is not None else None)
        )
        if "SERVO_BENCH_RUNTIME_ID" in command and "id -u" in command:
            uid, gid = self._identity
            return ExecResult(
                stdout=f"\nSERVO_BENCH_RUNTIME_ID {uid} {gid}\n",
                return_code=0,
            )
        return ExecResult(stdout="", return_code=0)


def test_adapter_identity_and_version_contract(tmp_path: Path) -> None:
    agent = _agent(tmp_path)
    assert ServoAgent.name() == "servo"
    assert ServoAgent.capabilities.base_url is True
    assert agent.get_version_command() == f"{REMOTE_SERVO_PATH} --version"
    assert agent.parse_version("0.1.2 abc x86_64-unknown-linux-musl") == "0.1.2"
    assert agent.parse_version("") == ""
    assert parse_version("1.0\n") == "1.0"


def test_run_environment_uses_openai_endpoint(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    monkeypatch.delenv("OPENAI_BASE_URL", raising=False)
    monkeypatch.delenv("OPENAI_API_BASE", raising=False)
    agent = _agent(tmp_path)
    connection = agent.model_connection
    env = build_run_env(connection, agent.model_name)
    assert env["OPENAI_API_KEY"] == "test-key"
    assert env["SERVO_API_KEY_ENV"] == "OPENAI_API_KEY"
    assert env["SERVO_MODEL"] == CANONICAL_MODEL
    assert env["SERVO_BASE_URL"] == "https://api.openai.com/v1"
    assert env["SERVO_HOME"] == REMOTE_SERVO_HOME

    alias = build_run_env(_agent(tmp_path, "gpt-6.2-sol").model_connection, "gpt-6.2-sol")
    assert alias["SERVO_MODEL"] == CANONICAL_MODEL


def test_run_environment_honors_custom_base_url(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    monkeypatch.setenv("OPENAI_BASE_URL", "https://example.test/v1")
    agent = _agent(tmp_path)
    env = build_run_env(agent.model_connection, agent.model_name)
    assert env["SERVO_BASE_URL"] == "https://example.test/v1"
    assert env["SERVO_HOME"] == REMOTE_SERVO_HOME


def test_run_environment_preserves_explicit_servo_home(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    connection = _agent(tmp_path).model_connection
    custom = replace(connection, env={**connection.env, "SERVO_HOME": "/custom/servo-home"})
    assert build_run_env(custom, CANONICAL_MODEL)["SERVO_HOME"] == "/custom/servo-home"
    empty = replace(connection, env={**connection.env, "SERVO_HOME": ""})
    assert build_run_env(empty, CANONICAL_MODEL)["SERVO_HOME"] == REMOTE_SERVO_HOME


def test_run_environment_requires_a_model(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    connection = _agent(tmp_path).model_connection
    empty = ResolvedModelConnection(
        provider=None,
        model_id=None,
        env=connection.env,
    )
    with pytest.raises(ValueError, match="SERVO_MODEL"):
        build_run_env(empty, None)


def test_credential_check_requires_key_for_default_endpoint() -> None:
    connection = ResolvedModelConnection(
        provider="openai",
        candidate_base_url="https://api.openai.com/v1",
    )
    with pytest.raises(MissingModelCredentialError, match="no nonempty model API key"):
        ServoAgent.check_model_credentials(connection, kwargs={}, env={})

    connection = replace(connection, api_key="test-key")
    ServoAgent.check_model_credentials(connection, kwargs={}, env={})

    keyless = ResolvedModelConnection(
        provider="openai",
        candidate_base_url="https://example.test/v1",
        user_supplied_base_url="https://example.test/v1",
    )
    with pytest.raises(MissingModelCredentialError, match="no nonempty model API key"):
        ServoAgent.check_model_credentials(keyless, kwargs={}, env={})

    keyed_custom = replace(keyless, api_key="test-key")
    ServoAgent.check_model_credentials(keyed_custom, kwargs={}, env={})


def test_run_command_records_servo_artifacts() -> None:
    command = build_run_command(
        logs_dir=PurePosixPath("/logs/agent"),
        instruction_path=PurePosixPath(REMOTE_INSTRUCTION_PATH),
    )
    assert f"{REMOTE_SERVO_PATH} run --permissions all --no-stream --json -" in command
    assert command.index("mkdir -p /logs/agent") < command.index(f"{REMOTE_SERVO_PATH} run")
    assert f"${{SERVO_HOME:-{REMOTE_SERVO_HOME}}}" in command
    assert "> /logs/agent/servo.jsonl" in command
    assert "2> /logs/agent/servo.stderr" in command
    assert "> /logs/agent/servo.exit_code" in command
    assert "exit 0" in command


def test_install_uploads_binary_and_marks_it_executable(tmp_path: Path) -> None:
    binary = tmp_path / "servo"
    binary.write_text("#!/bin/sh\necho servo\n", encoding="utf-8")
    environment = _FakeEnvironment()
    agent = _agent(tmp_path, servo_bin=str(binary))

    asyncio.run(agent.install(environment))

    assert [(upload.source, upload.target) for upload in environment.uploads] == [
        (binary, REMOTE_SERVO_PATH)
    ]
    assert len(environment.execs) == 1
    assert environment.execs[0].user == "root"
    assert f"chmod 0755 {REMOTE_SERVO_PATH}" in environment.execs[0].command


def test_install_rejects_missing_binary(tmp_path: Path) -> None:
    environment = _FakeEnvironment()
    agent = _agent(tmp_path, servo_bin=str(tmp_path / "missing-servo"))

    with pytest.raises(FileNotFoundError, match="servo binary not found"):
        asyncio.run(agent.install(environment))

    assert environment.uploads == []
    assert environment.execs == []


def test_configure_prepares_agent_owned_logs_dir_for_non_root_container(tmp_path: Path) -> None:
    environment = _FakeEnvironment(identity=(1001, 1002))
    agent = _agent(tmp_path)
    logs_dir = agent.environment_logs_dir.as_posix()

    asyncio.run(agent.configure(environment))

    assert len(environment.execs) == 2
    identity, mkdir = environment.execs
    assert identity.user is None
    assert "SERVO_BENCH_RUNTIME_ID" in identity.command
    assert mkdir.user == "root"
    assert f"mkdir -p {logs_dir}" in mkdir.command
    assert f"chown -R 1001:1002 {logs_dir}" in mkdir.command
    assert f"chmod 700 {logs_dir}" in mkdir.command


def test_run_uploads_instruction_and_forwards_command_and_env(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    monkeypatch.delenv("OPENAI_BASE_URL", raising=False)
    monkeypatch.delenv("OPENAI_API_BASE", raising=False)
    environment = _FakeEnvironment(identity=(1000, 2000))
    agent = _agent(tmp_path)

    asyncio.run(agent.run("do the work", environment, AgentContext()))

    assert len(environment.uploads) == 1
    upload = environment.uploads[0]
    assert upload.target == REMOTE_INSTRUCTION_PATH
    assert upload.content == "do the work"
    assert not upload.source.exists()

    assert len(environment.execs) == 3
    identity, chown, run = environment.execs
    assert identity.user is None
    assert "SERVO_BENCH_RUNTIME_ID" in identity.command
    assert identity.env is None
    assert chown.user == "root"
    assert f"chown 1000:2000 {REMOTE_INSTRUCTION_PATH}" in chown.command
    assert f"chmod 600 {REMOTE_INSTRUCTION_PATH}" in chown.command
    assert run.user is None
    assert (
        build_run_command(
            logs_dir=agent.environment_logs_dir,
            instruction_path=PurePosixPath(REMOTE_INSTRUCTION_PATH),
        )
        in run.command
    )
    assert run.env == build_run_env(agent.model_connection, agent.model_name)


def test_run_cleans_up_instruction_file_when_upload_fails(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("OPENAI_API_KEY", "test-key")
    environment = _FakeEnvironment(fail_upload_target=REMOTE_INSTRUCTION_PATH)
    agent = _agent(tmp_path)

    with pytest.raises(OSError, match="upload failed"):
        asyncio.run(agent.run("do the work", environment, AgentContext()))

    assert len(environment.uploads) == 1
    assert not environment.uploads[0].source.exists()
    assert len(environment.execs) == 1
    assert "SERVO_BENCH_RUNTIME_ID" in environment.execs[0].command


def test_populate_context_reads_usage_and_fixed_cost(tmp_path: Path) -> None:
    (tmp_path / "servo.jsonl").write_text(
        "\n".join(
            [
                '{"type":"model.response","usage":{"input_tokens":1000000,'
                '"cached_tokens":200000,"output_tokens":50000}}',
                '{"type":"model.response","usage":{"input_tokens":0,'
                '"cached_tokens":0,"output_tokens":0}}',
                '{"type":"turn.finished","turn_id":"turn-1","reason":"completed"}',
            ]
        )
        + "\n",
        encoding="utf-8",
    )
    context = AgentContext()
    _agent(tmp_path).populate_context_post_run(context)
    assert context.n_input_tokens == 1_000_000
    assert context.n_cache_tokens == 200_000
    assert context.n_output_tokens == 50_000
    assert context.cost_usd == pytest.approx(2.12)
    assert context.model_usage is not None
    usage = context.model_usage[CANONICAL_MODEL]
    assert usage.n_input_tokens == 1_000_000
    assert usage.n_cache_tokens == 200_000
    assert usage.n_output_tokens == 50_000
    assert usage.cost_usd == pytest.approx(2.12)
    assert context.metadata == {
        "servo_turn_completions": [{"reason": "completed", "turn_id": "turn-1", "stopped_by": None}]
    }


def test_populate_context_without_artifact_leaves_context_empty(tmp_path: Path) -> None:
    context = AgentContext()
    _agent(tmp_path).populate_context_post_run(context)
    assert context.is_empty()
