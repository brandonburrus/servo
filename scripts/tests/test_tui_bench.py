"""Self-tests for scripts/tui-bench.py."""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "tui-bench.py"
spec = importlib.util.spec_from_file_location("tui_bench", SCRIPT)
bench = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(bench)


class TuiBenchTest(unittest.TestCase):
    def test_summary_records_medians_and_samples(self) -> None:
        result = bench.summarize([100.0, 120.0, 110.0], [10.0], [], 3)
        self.assertEqual(result["runs"], 3)
        self.assertEqual(result["cold_start_ms"]["median"], 110.0)
        self.assertEqual(result["keypress_ms"]["worst"], 10.0)
        self.assertNotIn("idle_rss_mb", result)

    def test_regression_uses_the_20_percent_rule_on_medians(self) -> None:
        baseline = {"cold_start_ms": {"median": 100.0}, "idle_rss_mb": {"median": 40.0}}
        current = {
            "cold_start_ms": {"median": 120.0},
            "idle_rss_mb": {"median": 48.0},
        }
        self.assertEqual(bench.regressions(current, baseline, 20.0), [])
        current["idle_rss_mb"]["median"] = 48.1
        failed = bench.regressions(current, baseline, 20.0)
        self.assertEqual([name for name, *_ in failed], ["idle_rss_mb"])

    def test_missing_baseline_metric_is_not_a_regression(self) -> None:
        current = {"cold_start_ms": {"median": 100.0}}
        self.assertEqual(bench.regressions(current, {}, 20.0), [])
        self.assertEqual(bench.regressions(current, {"cold_start_ms": {"median": 0}}, 20.0), [])


if __name__ == "__main__":
    unittest.main()
