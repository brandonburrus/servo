"""Self-tests for scripts/affected.py, and a check of its map against the sources."""

from __future__ import annotations

import json
import re
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import affected  # noqa: E402

# A program made of a core and two plugins, as this one is: plugins know the SDK only.
SDK, CORE, TUI, MCP = (f"servo-agent-{name}" for name in ("sdk", "core", "tui", "plugin-mcp"))
CLI, E2E, SANDBOX = affected.CLI_CRATE, affected.E2E_CRATE, affected.SANDBOX_CRATE


class SelectTest(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.crates = affected.Workspace(
            {
                SDK: self.root / "sdk",
                CORE: self.root / "core",
                TUI: self.root / "plugins/tui",
                MCP: self.root / "plugins/mcp",
                SANDBOX: self.root / "plugins/sandbox",
                CLI: self.root / "cli",
                E2E: self.root / "testing/e2e",
            },
            {
                SDK: {CORE, TUI, MCP, SANDBOX, CLI, E2E},
                CORE: {CLI, E2E},
                TUI: {CLI},
                MCP: {CLI},
                SANDBOX: {CLI},
                CLI: {E2E},
                E2E: set(),
            },
        )

    def plan(self, *paths: str) -> dict[str, object]:
        planned = affected.outputs(
            affected.select(self.root, list(paths), self.crates), self.crates
        )
        return {
            "unit": [group["name"] for group in json.loads(planned["unit"])],
            "e2e": json.loads(planned["e2e"]),
            "macos": json.loads(planned["macos"]),
            "linux_sandbox": json.loads(planned["linux_sandbox"]),
            "lint": json.loads(planned["lint"]),
            "app": json.loads(planned["app"]),
            "floors": planned["floors"],
        }

    def test_a_plugin_runs_its_own_tests_and_those_of_the_program(self) -> None:
        planned = affected.select(self.root, ["plugins/mcp/src/lib.rs"], self.crates)
        self.assertEqual(planned.tested, {MCP, CLI, E2E})
        self.assertEqual(
            json.loads(affected.outputs(planned, self.crates)["unit"]),
            [
                {"name": "cli", "packages": f"-p {CLI}"},
                {"name": affected.OTHERS, "packages": f"-p {MCP}"},
            ],
        )
        self.assertEqual(self.plan("plugins/mcp/src/lib.rs")["floors"], MCP)

    def test_core_leaves_the_plugins_out(self) -> None:
        planned = self.plan("core/src/lib.rs")
        self.assertEqual(planned["unit"], ["core", "cli"])
        self.assertEqual(planned["macos"], [])

    def test_macos_runs_for_the_sandbox_and_the_permissions(self) -> None:
        self.assertEqual(
            self.plan("spec/log.md", "core/src/permissions/word.rs")["macos"],
            ["unit", "cli", "e2e"],
        )
        self.assertEqual(self.plan("cli/src/sandbox/tests.rs")["macos"], ["cli", "e2e"])

    def test_the_linux_sandbox_is_tried_when_it_changes(self) -> None:
        self.assertTrue(self.plan("plugins/sandbox/src/linux.rs")["linux_sandbox"])
        self.assertTrue(self.plan("Taskfile.yml")["linux_sandbox"])
        for path in ("plugins/mcp/src/lib.rs", "cli/src/sandbox/tests.rs", "Cargo.lock"):
            with self.subTest(path=path):
                self.assertFalse(self.plan(path)["linux_sandbox"])

    def test_macos_is_left_out_when_everything_else_runs(self) -> None:
        self.assertEqual(self.plan("Cargo.lock")["macos"], [])
        self.assertEqual(self.plan("Taskfile.yml")["macos"], ["unit", "cli", "e2e"])

    def test_the_mac_app_runs_for_itself_and_its_types(self) -> None:
        planned = self.plan("app/page/src/main.tsx")
        self.assertEqual((planned["unit"], planned["e2e"], planned["macos"]), ([], False, []))
        self.assertTrue(planned["app"])
        self.assertTrue(self.plan("app/page/src/servo-protocol.ts")["app"])
        self.assertTrue(self.plan("Taskfile.yml")["app"])
        # The app reads and answers the pages of `/undo` in a view of its own.
        self.assertTrue(self.plan("plugins/checkpoints/src/undo.rs")["app"])
        # The Linux app's package has a servo that the app asks for updates.
        for path in ("scripts/linux-package.py", "cli/src/mac_app.rs", "cli/src/update/daily.rs"):
            with self.subTest(path=path):
                self.assertTrue(self.plan(path)["app"])
        for path in ("Cargo.lock", "core/src/lib.rs"):
            with self.subTest(path=path):
                self.assertFalse(self.plan(path)["app"])

    def test_macos_runs_whole_on_main_and_for_a_release(self) -> None:
        planned = affected.outputs(affected.full(self.crates, "a test"), self.crates)
        self.assertEqual(json.loads(planned["macos"]), ["unit", "cli", "e2e"])

    def test_the_sdk_affects_every_crate(self) -> None:
        planned = affected.select(self.root, ["protocol/src/lib.rs"], self.crates)
        self.assertEqual(planned.tested, set(self.crates.dirs))

    def test_the_end_to_end_tests_alone_need_no_unit_run(self) -> None:
        planned = self.plan("testing/e2e/tests/tui.rs")
        self.assertEqual((planned["unit"], planned["e2e"], planned["macos"]), ([], True, []))
        self.assertEqual(planned["floors"], "")

    def test_the_spec_needs_neither_a_test_nor_lint(self) -> None:
        self.assertEqual(
            self.plan("spec/log.md"),
            {
                "unit": [],
                "e2e": False,
                "macos": [],
                "linux_sandbox": False,
                "lint": False,
                "app": False,
                "floors": "",
            },
        )

    def test_a_docs_page_runs_only_the_tests_of_what_reads_it(self) -> None:
        self.assertEqual(
            self.plan("docs/content/latest/use/sessions.mdx"),
            {
                "unit": ["cli"],
                "e2e": False,
                "macos": [],
                "linux_sandbox": False,
                "lint": False,
                "app": False,
                "floors": "",
            },
        )
        for page in ("config-json", "models", "terminal"):
            with self.subTest(page=page):
                path = f"docs/content/latest/reference/configuration/{page}.mdx"
                self.assertEqual(self.plan(path)["unit"], ["core", "cli"])
        # Its examples are run.
        guide = self.plan("docs/content/latest/reference/programmatic-agents.mdx")
        self.assertTrue(guide["e2e"])
        self.assertEqual(self.plan("docs/src/lib/nav.ts")["unit"], [])

    def test_what_can_change_any_test_runs_everything(self) -> None:
        for path in (
            "Cargo.lock",
            "Cargo.toml",
            "Taskfile.yml",
            "rust-toolchain.toml",
            ".config/nextest.toml",
            ".github/workflows/ci.yml",
            "scripts/affected.py",
            "scripts/check-coverage.py",
            "something/new.rs",
        ):
            with self.subTest(path=path):
                planned = affected.select(self.root, ["spec/log.md", path], self.crates)
                self.assertIn(path, planned.everything)
                self.assertEqual(planned.tested, set(self.crates.dirs))

    def test_a_job_turns_on_the_features_of_its_crates_but_fuzz(self) -> None:
        crates = affected.Workspace({}, {}, {MCP: {"default", "fuzz", "schema"}, TUI: {"extra"}})
        self.assertEqual(affected.flags({MCP}, crates), f"-p {MCP} --features {MCP}/schema")
        self.assertEqual(affected.flags({SDK}, crates), f"-p {SDK}")

    def test_every_crate_is_in_a_group(self) -> None:
        planned = affected.outputs(affected.full(self.crates, "a test"), self.crates)
        listed = " ".join(group["packages"] for group in json.loads(planned["unit"]))
        self.assertEqual(
            sorted(listed.replace("-p ", "").split()), sorted(set(self.crates.dirs) - {E2E})
        )


class MapTest(unittest.TestCase):
    """The map says which crates read a file outside of them; the sources say who does."""

    READS = (
        re.compile(r'include(?:_str|_bytes)?!\(\s*"([^"]+)"'),
        re.compile(r'#\[path = "([^"]+)"\]'),
    )
    JOINED = re.compile(r'env!\("CARGO_MANIFEST_DIR"\)\s*\)\s*\.join\(\s*"([^"]+)"')

    def outside_reads(self, crates: affected.Workspace) -> set[tuple[str, str]]:
        found: set[tuple[str, Path]] = set()
        for name, directory in crates.dirs.items():
            for path in directory.rglob("*"):
                if "target" in path.relative_to(directory).parts:
                    continue
                if path.is_symlink():
                    found.add((name, path.resolve()))
                elif path.suffix == ".rs":
                    source = path.read_text()
                    for pattern in self.READS:
                        found |= {
                            (name, (path.parent / read).resolve())
                            for read in pattern.findall(source)
                        }
                    found |= {
                        (name, (directory / read).resolve()) for read in self.JOINED.findall(source)
                    }
        return {
            (name, path.relative_to(ROOT).as_posix() + ("/" if path.is_dir() else ""))
            for name, path in found
            if not path.is_relative_to(crates.dirs[name])
            and not path.is_relative_to(ROOT / "target")
            # A build writes it, so it is in no change.
            and path != ROOT / "app/page/dist"
        }

    def test_the_map_names_every_file_that_a_crate_reads_outside_of_it(self) -> None:
        crates = affected.workspace(ROOT)
        reads = self.outside_reads(crates)
        # The scan has to find something, or it proves nothing.
        self.assertIn(("servo-agent", "docs/content/latest/"), reads)
        self.assertIn(("servo-agent-core", "testing/project-walk/cases.rs"), reads)
        missing = []
        for name, path in sorted(reads):
            owner = crates.owner(ROOT / path)
            # A change to a crate runs the tests of its dependents as it is.
            if owner and name in affected.with_dependents({owner}, crates.dependents):
                continue
            if name not in affected.readers(path):
                missing.append(f"{name} reads {path}")
        self.assertEqual(missing, [], "add these to TEST_INPUTS in scripts/affected.py")

    def test_the_named_crates_and_files_are_there(self) -> None:
        crates = affected.workspace(ROOT)
        named = {crate for group in affected.GROUPS.values() for crate in group}
        named |= {crate for readers in affected.TEST_INPUTS.values() for crate in readers}
        named |= {affected.E2E_CRATE, affected.CLI_CRATE, *affected.NATIVE_CRATES}
        self.assertLessEqual(named, set(crates.dirs))
        for path in (*affected.TEST_INPUTS, *affected.NATIVE_PATHS):
            with self.subTest(path=path):
                self.assertTrue((ROOT / path).exists())


if __name__ == "__main__":
    unittest.main()
