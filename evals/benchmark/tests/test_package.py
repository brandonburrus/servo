def test_version_is_exposed() -> None:
    from servo_bench import __version__

    assert __version__ == "0.0.0"


def test_entry_point_requires_run_subcommand() -> None:
    from servo_bench.__main__ import main

    assert main() == 2
