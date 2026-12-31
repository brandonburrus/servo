"""The suites, by name."""

from servo_bench.evals.suites import goals, memory, reflection, reviewer, wide

SUITES = {
    suite.name: suite
    for suite in (memory.SUITE, goals.SUITE, wide.SUITE, reflection.SUITE, reviewer.SUITE)
}
