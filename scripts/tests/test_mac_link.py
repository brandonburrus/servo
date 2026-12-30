"""Self-tests for scripts/mac-link.py."""

from __future__ import annotations

import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "mac-link.py"
spec = importlib.util.spec_from_file_location("mac_link", SCRIPT)
assert spec is not None and spec.loader is not None
mac_link = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mac_link)


class MacLinkTests(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)
        self.parts = self.scratch / "parts"
        self.parts.mkdir()
        self.output = self.scratch / "servo"
        # Two crates can have files of one name, in different folders.
        for folder, text in (("a", "first"), ("b", "second")):
            (self.scratch / folder).mkdir()
            (self.scratch / folder / "lib.rlib").write_text(text)
        self.arguments = [
            f"{self.scratch}/a/lib.rlib",
            "-lSystem",
            f"{self.scratch}/b/lib.rlib",
            "-framework",
            "Security",
            "-L",
            f"{self.scratch}/a",
            "-o",
            str(self.output),
            "-Wl,-dead_strip",
        ]

    def test_the_linker_gets_the_same_files_and_options_in_the_same_order(self) -> None:
        mac_link.collect(self.arguments, self.parts)
        self.assertTrue(self.output.is_file())

        arguments = mac_link.link_arguments(self.parts)
        self.assertEqual(Path(arguments[0]).read_text(), "first")
        self.assertEqual(Path(arguments[2]).read_text(), "second")
        options = ["-lSystem", "-framework", "Security", "-Wl,-dead_strip"]
        self.assertEqual([a for a in arguments if not a.startswith("/")], options)

    def test_arguments_can_come_in_a_file(self) -> None:
        listed = self.scratch / "linker-arguments"
        listed.write_text("\n".join(f'"{argument}"' for argument in self.arguments))
        mac_link.collect([f"@{listed}"], self.parts)
        self.assertEqual(len(mac_link.link_arguments(self.parts)), 6)

    def test_rustc_runs_the_script_as_its_linker(self) -> None:
        environment = os.environ | {mac_link.PARTS: str(self.parts)}
        command = [sys.executable, str(SCRIPT), *self.arguments]
        subprocess.run(command, env=environment, check=True)
        self.assertTrue((self.parts / mac_link.ARGUMENTS).is_file())

    def test_a_path_that_would_not_reach_the_mac_is_refused(self) -> None:
        arguments = [*self.arguments, "-Wl,-exported_symbols_list,/tmp/list"]
        with self.assertRaisesRegex(mac_link.LinkError, "names a path"):
            mac_link.collect(arguments, self.parts)

    def test_a_second_program_is_refused(self) -> None:
        mac_link.collect(self.arguments, self.parts)
        with self.assertRaisesRegex(mac_link.LinkError, "ran twice"):
            mac_link.collect(self.arguments, self.parts)

    def test_only_a_mac_is_compiled_for(self) -> None:
        with self.assertRaisesRegex(mac_link.LinkError, "not a Mac target"):
            mac_link.compile_parts("x86_64-unknown-linux-musl", self.scratch / "new")

    def test_the_real_linker_writes_the_program_and_it_is_stripped(self) -> None:
        mac_link.collect(self.arguments, self.parts)
        binary = self.scratch / "out" / "servo"
        with mock.patch.object(mac_link.subprocess, "run") as run:
            mac_link.link(self.parts, binary)
        linked, stripped = (call.args[0] for call in run.call_args_list)
        self.assertEqual((linked[0], linked[-2:]), ("cc", ["-o", str(binary)]))
        self.assertEqual(stripped, ["strip", str(binary)])


if __name__ == "__main__":
    unittest.main()
