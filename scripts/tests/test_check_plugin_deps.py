"""Self-tests for scripts/check-plugin-deps.py against real fixture manifests."""

from __future__ import annotations

import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "check-plugin-deps.py"
spec = importlib.util.spec_from_file_location("check_plugin_deps", SCRIPT)
checker = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(checker)


def manifest(name: str, dependencies: str = "") -> str:
    return f'[package]\nname = "{name}"\nversion = "0.0.0"\nedition = "2024"\n\n{dependencies}\n'


class PluginDepsTest(unittest.TestCase):
    def run_case(self, plugin_dependencies: str, extra: dict[str, str] | None = None) -> list[str]:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "plugins" / "sample").mkdir(parents=True)
            (root / "plugin-sdk").mkdir()
            (root / "core").mkdir()
            extra = extra or {}
            for relative in extra:
                (root / relative).parent.mkdir(parents=True, exist_ok=True)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["plugin-sdk", "core", "plugins/*"]\nresolver = "2"\n'
            )

            def write_package(relative: str, contents: str) -> None:
                target = root / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(contents)
                (target.parent / "src").mkdir(exist_ok=True)
                (target.parent / "src" / "lib.rs").write_text("")

            write_package("plugin-sdk/Cargo.toml", manifest("servo-agent-plugin-sdk"))
            write_package("core/Cargo.toml", manifest("servo-agent-core"))
            write_package(
                "plugins/sample/Cargo.toml",
                manifest("servo-agent-plugin-sample", plugin_dependencies),
            )
            for relative, contents in extra.items():
                write_package(relative, contents)
            # Generate the lockfile before the checker's `--locked` metadata call.
            subprocess.run(
                ["cargo", "metadata", "--format-version", "1", "--offline"],
                cwd=root,
                check=True,
                capture_output=True,
            )
            metadata = checker.metadata_for(root)
            _, problems = checker.offenders(metadata, root)
            return problems

    def test_sdk_and_third_party_are_allowed(self) -> None:
        problems = self.run_case(
            '[dependencies]\nservo-agent-plugin-sdk = { path = "../../plugin-sdk" }\n',
            {"third/Cargo.toml": manifest("third")},
        )
        self.assertEqual(problems, [])

    def test_target_specific_dependency_is_seen(self) -> None:
        problems = self.run_case(
            "[target.'cfg(unix)'.dependencies]\nservo-agent-core = { path = \"../../core\" }\n"
        )
        self.assertTrue(any("servo-agent-core" in problem for problem in problems), problems)

    def test_renamed_package_is_seen(self) -> None:
        problems = self.run_case(
            '[dependencies]\ncore_alias = { package = "servo-agent-core", path = "../../core" }\n'
        )
        self.assertTrue(any("servo-agent-core" in problem for problem in problems), problems)

    def test_optional_dependency_is_seen(self) -> None:
        problems = self.run_case(
            '[dependencies]\nservo-agent-core = { path = "../../core", optional = true }\n'
        )
        self.assertTrue(any("servo-agent-core" in problem for problem in problems), problems)

    def test_dev_and_build_dependencies_are_seen(self) -> None:
        dev = self.run_case('[dev-dependencies]\nservo-agent-core = { path = "../../core" }\n')
        build = self.run_case('[build-dependencies]\nservo-agent-core = { path = "../../core" }\n')
        self.assertTrue(any("servo-agent-core" in problem for problem in dev), dev)
        self.assertTrue(any("servo-agent-core" in problem for problem in build), build)

    def test_transitive_dependency_is_seen(self) -> None:
        extra = {
            "helper/Cargo.toml": manifest(
                "helper", '[dependencies]\nservo-agent-core = { path = "../core" }\n'
            )
        }
        problems = self.run_case('[dependencies]\nhelper = { path = "../../helper" }\n', extra)
        self.assertTrue(
            any("servo-agent-core" in problem and "helper" in problem for problem in problems),
            problems,
        )


if __name__ == "__main__":
    unittest.main()
