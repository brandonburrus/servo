import pytest

from servo_bench import __version__
from servo_bench.__main__ import main


def test_version_is_exposed() -> None:
    assert __version__ == "0.0.0"


def test_a_command_is_needed(capsys: pytest.CaptureFixture[str]) -> None:
    with pytest.raises(SystemExit) as ended:
        main([])
    assert ended.value.code == 2
    assert "{benchmark,evals}" in capsys.readouterr().err
