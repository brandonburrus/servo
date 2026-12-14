from dataclasses import replace
from pathlib import Path, PurePosixPath

import pytest
from harbor.agents.agent_auth_resolution import (
    MissingModelCredentialError,
    ResolvedModelConnection,
)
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


def _agent(tmp_path: Path, model_name: str = CANONICAL_MODEL) -> ServoAgent:
    return ServoAgent(
        logs_dir=tmp_path,
        model_name=model_name,
        servo_bin="/host/servo",
    )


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
    assert f"{REMOTE_SERVO_PATH} run --no-stream --json -" in command
    assert command.index("mkdir -p /logs/agent") < command.index(f"{REMOTE_SERVO_PATH} run")
    assert f"${{SERVO_HOME:-{REMOTE_SERVO_HOME}}}" in command
    assert "> /logs/agent/servo.jsonl" in command
    assert "2> /logs/agent/servo.stderr" in command
    assert "> /logs/agent/servo.exit_code" in command
    assert "exit 0" in command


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
