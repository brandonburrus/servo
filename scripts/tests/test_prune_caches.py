"""Self-tests for scripts/prune-caches.py: which caches it may delete."""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "prune-caches.py"
spec = importlib.util.spec_from_file_location("prune_caches", SCRIPT)
prune_caches = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(prune_caches)

OLD, NEW = "0123456789ab", "ba9876543210"


def cache(key: str, day: int, ref: str = "refs/heads/main") -> dict:
    return {"key": key, "ref": ref, "created_at": f"2026-12-{day:02}T00:00:00Z"}


class PruneTest(unittest.TestCase):
    def deleted(self, *caches: dict) -> list[str]:
        return [found["key"] for found in prune_caches.replaced(list(caches))]

    def test_only_the_newest_of_a_series_stays(self) -> None:
        for old, new in (
            (
                f"deps-test-sdk and plugins-{OLD}-Linux-x64",
                f"deps-test-sdk and plugins-{NEW}-Linux-x64",
            ),
            ("docs-npm-Linux-" + "a" * 64, "docs-npm-Linux-" + "b" * 64),
            ("fuzz-corpus-sse_parser-52-1", "fuzz-corpus-sse_parser-53-1"),
            ("setup-uv-2-x-3.14.4-" + "a" * 64, "setup-uv-2-x-3.14.4-" + "b" * 64),
            (
                f"packages-webkit-ubuntu24-20261220.14.1-{OLD}",
                f"packages-webkit-ubuntu24-20270103.2.1-{OLD}",
            ),
        ):
            with self.subTest(old):
                self.assertEqual([old], self.deleted(cache(old, 1), cache(new, 2)))
                self.assertEqual([old], self.deleted(cache(new, 2), cache(old, 1)))

    def test_jobs_and_platforms_do_not_replace_each_other(self) -> None:
        self.assertEqual(
            [],
            self.deleted(
                cache(f"deps-e2e-{OLD}-Linux-x64", 1),
                cache(f"deps-servo-{NEW}-Linux-x64", 2),
                cache(f"deps-e2e-{NEW}-macOS-arm64", 3),
            ),
        )

    def test_other_branches_and_unknown_keys_are_left_alone(self) -> None:
        key = f"deps-e2e-{OLD}-Linux-x64"
        self.assertEqual(
            [],
            self.deleted(
                cache(key, 1, "refs/pull/1/merge"),
                cache(f"deps-e2e-{NEW}-Linux-x64", 2),
                cache("v0-rust-tui-test-Linux-x64-e1dbc36b-a75f5af1", 1),
                cache("v0-rust-tui-test-Linux-x64-e1dbc36b-e11093b4", 2),
                cache("cargo-fuzz-0.13.2-Linux", 1),
            ),
        )


if __name__ == "__main__":
    unittest.main()
