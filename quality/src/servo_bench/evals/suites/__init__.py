"""The suites, by name."""

from servo_bench.evals.suites import goals, memory, wide

SUITES = {suite.name: suite for suite in (memory.SUITE, goals.SUITE, wide.SUITE)}
